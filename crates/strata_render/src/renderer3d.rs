//! The 3D mesh renderer: depth buffer, meshes, PBR materials and lights, culling and
//! instanced drawing (FR-6.2 – FR-6.5).

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use strata_core::math::{Mat3, Mat4};
use wgpu::util::DeviceExt;

use crate::camera3d::{Camera3D, Camera3DUniform, Frustum};
use crate::light::{Lights, LightsUniform};
use crate::mesh::{BoundingSphere, MeshData, MeshId, Vertex3D};
use crate::texture::{ColorSpace, SamplerFilter, Texture2D, TextureId};

/// The depth buffer format (FR-6.2).
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Opaque handle to a material created with
/// [`RenderContext::create_material`](crate::RenderContext::create_material); a runtime id
/// like [`MeshId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct MaterialId(pub u32);

/// How a mesh surface looks: glTF's metallic-roughness PBR model (FR-6.4).
///
/// Every factor multiplies its texture; a missing texture counts as white (a flat normal
/// for the normal map). Colour textures (base colour, emissive) should be sRGB, the others
/// linear ([`RenderContext::create_linear_texture_rgba8`]). All textures are sampled with
/// repeat addressing and the base colour texture's filter.
///
/// [`RenderContext::create_linear_texture_rgba8`]: crate::RenderContext::create_linear_texture_rgba8
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Material {
    /// Linear RGBA multiplier for the base colour texture. Alpha is written to the frame
    /// but does not blend: meshes are opaque.
    pub base_color: [f32; 4],
    /// The base colour (albedo) texture.
    pub base_color_texture: Option<TextureId>,
    /// `0` for a dielectric (plastic, stone, wood), `1` for a bare metal.
    pub metallic: f32,
    /// `0` for a mirror finish, `1` for a fully rough one.
    pub roughness: f32,
    /// Roughness in green and metallic in blue, as in glTF (linear).
    pub metallic_roughness_texture: Option<TextureId>,
    /// A tangent-space normal map (linear), green pointing up the image as in glTF. Needs
    /// mesh tangents ([`MeshData::generate_tangents`]).
    pub normal_texture: Option<TextureId>,
    /// How strongly the normal map tilts the surface; `1` as authored.
    pub normal_scale: f32,
    /// Ambient occlusion in red (linear). It darkens the ambient light only.
    pub occlusion_texture: Option<TextureId>,
    /// `0` ignores the occlusion texture, `1` applies it fully.
    pub occlusion_strength: f32,
    /// Light the surface gives off itself, linear RGB; black for none.
    pub emissive: [f32; 3],
    /// Multiplies `emissive`.
    pub emissive_texture: Option<TextureId>,
}

impl Default for Material {
    /// White, non-metallic, half rough.
    fn default() -> Self {
        Self::color([1.0; 4])
    }
}

impl Material {
    /// A plain, non-metallic, half-rough material of one colour.
    #[must_use]
    pub const fn color(base_color: [f32; 4]) -> Self {
        Self {
            base_color,
            base_color_texture: None,
            metallic: 0.0,
            roughness: 0.5,
            metallic_roughness_texture: None,
            normal_texture: None,
            normal_scale: 1.0,
            occlusion_texture: None,
            occlusion_strength: 1.0,
            emissive: [0.0; 3],
            emissive_texture: None,
        }
    }

    /// A non-metallic, half-rough material showing `texture`.
    #[must_use]
    pub const fn textured(texture: TextureId) -> Self {
        let mut material = Self::color([1.0; 4]);
        material.base_color_texture = Some(texture);
        material
    }

    /// The same material with these metallic and roughness factors.
    #[must_use]
    pub const fn with_metallic_roughness(mut self, metallic: f32, roughness: f32) -> Self {
        self.metallic = metallic;
        self.roughness = roughness;
        self
    }

    /// The same material with `texture` as its normal map.
    #[must_use]
    pub const fn with_normal_map(mut self, texture: TextureId) -> Self {
        self.normal_texture = Some(texture);
        self
    }

    /// The same material glowing with `emissive` (linear RGB).
    #[must_use]
    pub const fn with_emissive(mut self, emissive: [f32; 3]) -> Self {
        self.emissive = emissive;
        self
    }

    /// The textures it uses, with the colour space each should be in.
    fn textures(&self) -> [(Option<TextureId>, ColorSpace, &'static str); 5] {
        [
            (self.base_color_texture, ColorSpace::Srgb, "base colour"),
            (
                self.metallic_roughness_texture,
                ColorSpace::Linear,
                "metallic-roughness",
            ),
            (self.normal_texture, ColorSpace::Linear, "normal"),
            (self.occlusion_texture, ColorSpace::Linear, "occlusion"),
            (self.emissive_texture, ColorSpace::Srgb, "emissive"),
        ]
    }
}

/// One mesh to draw this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshDraw {
    /// The mesh.
    pub mesh: MeshId,
    /// Its material.
    pub material: MaterialId,
    /// Local to world.
    pub transform: Mat4,
}

/// What to draw in 3D this frame.
#[derive(Debug, Clone, Copy)]
pub struct Scene3D<'a> {
    /// The viewpoint.
    pub camera: &'a Camera3D,
    /// The meshes, in any order.
    pub draws: &'a [MeshDraw],
    /// The lights.
    pub lights: &'a Lights,
}

/// Counts from the last frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderStats {
    /// GPU draw calls, 2D and 3D.
    pub draw_calls: u32,
    /// Meshes drawn (after culling).
    pub meshes_drawn: u32,
    /// Meshes skipped by frustum culling (FR-6.5).
    pub meshes_culled: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct MaterialUniform {
    base_color: [f32; 4],
    /// Emissive colour in `rgb`.
    emissive: [f32; 4],
    /// Metallic, roughness, normal scale, occlusion strength.
    params: [f32; 4],
}

impl MaterialUniform {
    fn new(material: &Material) -> Self {
        let [r, g, b] = material.emissive;
        Self {
            base_color: material.base_color,
            emissive: [r, g, b, 0.0],
            params: [
                material.metallic,
                material.roughness,
                material.normal_scale,
                material.occlusion_strength,
            ],
        }
    }
}

/// Per-instance data: the model matrix and the normal matrix (inverse transpose of the
/// model's upper 3×3), at vertex locations 4–10.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
    normal: [[f32; 3]; 3],
}

impl InstanceRaw {
    const ATTRIBUTES: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        4 => Float32x4,
        5 => Float32x4,
        6 => Float32x4,
        7 => Float32x4,
        8 => Float32x3,
        9 => Float32x3,
        10 => Float32x3,
    ];

    const fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBUTES,
        }
    }

    fn new(model: &Mat4) -> Self {
        let linear = Mat3::from_mat4(*model);
        let det = linear.determinant();
        // A flattened (zero-scale) axis has no inverse; its normals are meaningless anyway.
        let normal = if det.abs() > f32::EPSILON {
            linear.inverse().transpose()
        } else {
            linear
        };
        Self {
            model: model.to_cols_array_2d(),
            normal: normal.to_cols_array_2d(),
        }
    }
}

struct GpuMesh {
    /// Kept to upload the mesh again to a new device (NFR-5.4).
    data: MeshData,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    bounds: BoundingSphere,
}

struct GpuMaterial {
    material: Material,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// A visible draw, sorted by winding, then material, then mesh, so equal runs become one
/// instanced call.
#[derive(Clone, Copy)]
struct Visible {
    /// Whether the transform mirrors the mesh, reversing its winding.
    mirrored: bool,
    key: u64,
    instance: InstanceRaw,
}

/// One instanced draw call.
struct Batch {
    mirrored: bool,
    material: u32,
    mesh: u32,
    instances: Range<u32>,
}

/// Owns everything the 3D pass needs. Per-frame buffers keep their capacity, so a steady
/// scene allocates nothing (NFR-5.3).
pub(crate) struct Renderer3D {
    pipeline_layout: wgpu::PipelineLayout,
    pipelines: Pipelines,
    camera_buffer: wgpu::Buffer,
    lights_buffer: wgpu::Buffer,
    frame_bind_group: wgpu::BindGroup,
    material_layout: wgpu::BindGroupLayout,
    repeat_samplers: [wgpu::Sampler; 2],
    white: wgpu::TextureView,
    flat_normal: wgpu::TextureView,
    /// Scratch space for choosing point lights.
    light_order: Vec<(f32, usize)>,
    meshes: Vec<GpuMesh>,
    materials: Vec<GpuMaterial>,
    /// Set when a texture changes, so material bind groups pick up the new view.
    materials_dirty: bool,
    depth_view: wgpu::TextureView,
    instance_buffer: wgpu::Buffer,
    instance_capacity: usize,
    visible: Vec<Visible>,
    instances: Vec<InstanceRaw>,
    batches: Vec<Batch>,
    /// The source of a shader that replaced [`MESH_SHADER`], if any.
    shader: Option<String>,
}

/// The built-in 3D mesh shader. A replacement passed to
/// [`RenderContext::reload_mesh_shader`](crate::RenderContext::reload_mesh_shader) must keep
/// its entry points (`vs_main`, `fs_main`), vertex inputs and bind groups.
pub const MESH_SHADER: &str = include_str!("mesh_3d.wgsl");

const INITIAL_INSTANCES: usize = 256;

impl Renderer3D {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        size: [u32; 2],
    ) -> Result<Self, String> {
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Frame3D Bind Group Layout"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
                uniform_entry(1, wgpu::ShaderStages::FRAGMENT),
            ],
        });
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Camera3D Uniform"),
            contents: bytemuck::bytes_of(&Camera3DUniform::new(&Camera3D::default())),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let lights_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Lights Uniform"),
            contents: bytemuck::bytes_of(&LightsUniform::new(
                &Lights::default(),
                strata_core::math::Vec3::ZERO,
                &mut Vec::new(),
            )),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let frame_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Frame3D Bind Group"),
            layout: &frame_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: lights_buffer.as_entire_binding(),
                },
            ],
        });

        let material_layout = material_layout(device);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Mesh3D Pipeline Layout"),
            bind_group_layouts: &[Some(&frame_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let pipelines = Pipelines::compile(device, &pipeline_layout, color_format, MESH_SHADER)?;

        let repeat_samplers = [SamplerFilter::Nearest, SamplerFilter::Linear].map(|filter| {
            let mode = match filter {
                SamplerFilter::Nearest => wgpu::FilterMode::Nearest,
                SamplerFilter::Linear => wgpu::FilterMode::Linear,
            };
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("Material Repeat Sampler"),
                address_mode_u: wgpu::AddressMode::Repeat,
                address_mode_v: wgpu::AddressMode::Repeat,
                address_mode_w: wgpu::AddressMode::Repeat,
                mag_filter: mode,
                min_filter: mode,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            })
        });

        let white = pixel_texture(device, queue, ColorSpace::Srgb, [255; 4], "White Texture");
        // Straight out of the surface: (0, 0, 1) in tangent space.
        let flat_normal = pixel_texture(
            device,
            queue,
            ColorSpace::Linear,
            [128, 128, 255, 255],
            "Flat Normal Texture",
        );
        let depth_view = create_depth_view(device, size);
        let instance_buffer = create_instance_buffer(device, INITIAL_INSTANCES);

        Ok(Self {
            pipeline_layout,
            pipelines,
            camera_buffer,
            lights_buffer,
            frame_bind_group,
            material_layout,
            repeat_samplers,
            white,
            flat_normal,
            light_order: Vec::new(),
            meshes: Vec::new(),
            materials: Vec::new(),
            materials_dirty: false,
            depth_view,
            instance_buffer,
            instance_capacity: INITIAL_INSTANCES,
            visible: Vec::with_capacity(INITIAL_INSTANCES),
            instances: Vec::with_capacity(INITIAL_INSTANCES),
            batches: Vec::new(),
            shader: None,
        })
    }

    /// A renderer on another device with this one's meshes, materials and shader, under the
    /// same ids (NFR-5.4). `textures` are the textures recreated on that device. A replaced
    /// shader that does not compile there falls back to [`MESH_SHADER`], with a warning.
    pub fn rebuild(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        color_format: wgpu::TextureFormat,
        size: [u32; 2],
        textures: &[Texture2D],
    ) -> Result<Self, String> {
        let mut fresh = Self::new(device, queue, color_format, size)?;
        if let Some(wgsl) = &self.shader {
            if fresh.reload_shader(device, color_format, wgsl).is_err() {
                log::warn!("The replaced mesh shader does not compile; using the built-in one");
            }
        }
        for mesh in &self.meshes {
            fresh.create_mesh(device, &mesh.data)?;
        }
        for material in &self.materials {
            fresh.create_material(device, textures, material.material)?;
        }
        Ok(fresh)
    }

    /// Recreates the depth buffer for a new surface size (FR-6.2).
    pub fn resize(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        self.depth_view = create_depth_view(device, size);
    }

    pub fn reload_shader(
        &mut self,
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        wgsl: &str,
    ) -> Result<(), String> {
        self.pipelines = Pipelines::compile(device, &self.pipeline_layout, color_format, wgsl)?;
        self.shader = (wgsl != MESH_SHADER).then(|| wgsl.to_owned());
        Ok(())
    }

    pub fn create_mesh(
        &mut self,
        device: &wgpu::Device,
        data: &MeshData,
    ) -> Result<MeshId, String> {
        let id = u32::try_from(self.meshes.len())
            .map(MeshId)
            .map_err(|_| "Mesh limit exceeded".to_owned())?;
        let mesh = upload_mesh(device, data)?;
        self.meshes.push(mesh);
        Ok(id)
    }

    pub fn update_mesh(
        &mut self,
        device: &wgpu::Device,
        id: MeshId,
        data: &MeshData,
    ) -> Result<(), String> {
        let slot = self
            .meshes
            .get_mut(id.0 as usize)
            .ok_or_else(|| format!("Unknown mesh {id:?}"))?;
        *slot = upload_mesh(device, data)?;
        Ok(())
    }

    pub fn mesh_bounds(&self, id: MeshId) -> Option<BoundingSphere> {
        self.meshes.get(id.0 as usize).map(|m| m.bounds)
    }

    pub fn create_material(
        &mut self,
        device: &wgpu::Device,
        textures: &[Texture2D],
        material: Material,
    ) -> Result<MaterialId, String> {
        let id = u32::try_from(self.materials.len())
            .map(MaterialId)
            .map_err(|_| "Material limit exceeded".to_owned())?;
        check_textures(&material, textures)?;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Material Uniform"),
            contents: bytemuck::bytes_of(&MaterialUniform::new(&material)),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let bind_group = self.material_bind_group(device, textures, &material, &uniform);
        self.materials.push(GpuMaterial {
            material,
            uniform,
            bind_group,
        });
        Ok(id)
    }

    pub fn update_material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        textures: &[Texture2D],
        id: MaterialId,
        material: Material,
    ) -> Result<(), String> {
        check_textures(&material, textures)?;
        let index = id.0 as usize;
        let Some(gpu) = self.materials.get(index) else {
            return Err(format!("Unknown material {id:?}"));
        };
        queue.write_buffer(
            &gpu.uniform,
            0,
            bytemuck::bytes_of(&MaterialUniform::new(&material)),
        );
        let bind_group = self.material_bind_group(device, textures, &material, &gpu.uniform);
        let gpu = &mut self.materials[index];
        gpu.material = material;
        gpu.bind_group = bind_group;
        Ok(())
    }

    pub fn material(&self, id: MaterialId) -> Option<Material> {
        self.materials.get(id.0 as usize).map(|m| m.material)
    }

    /// Marks material bind groups stale after a texture was replaced.
    pub const fn textures_changed(&mut self) {
        self.materials_dirty = true;
    }

    fn material_bind_group(
        &self,
        device: &wgpu::Device,
        textures: &[Texture2D],
        material: &Material,
        uniform: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let view = |id: Option<TextureId>, fallback| {
            id.and_then(|id| textures.get(id.0 as usize))
                .map_or(fallback, |t: &Texture2D| &t.view)
        };
        let filter = material
            .base_color_texture
            .and_then(|id| textures.get(id.0 as usize))
            .map_or(SamplerFilter::Linear, |t| t.filter);
        let sampler = match filter {
            SamplerFilter::Nearest => &self.repeat_samplers[0],
            SamplerFilter::Linear => &self.repeat_samplers[1],
        };
        let entry = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Material Bind Group"),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                entry(1, view(material.base_color_texture, &self.white)),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                entry(3, view(material.metallic_roughness_texture, &self.white)),
                entry(4, view(material.normal_texture, &self.flat_normal)),
                entry(5, view(material.occlusion_texture, &self.white)),
                entry(6, view(material.emissive_texture, &self.white)),
            ],
        })
    }

    /// Culls and sorts `scene`, and uploads the camera and instances. Returns
    /// `(drawn, culled)`.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        textures: &[Texture2D],
        scene: &Scene3D<'_>,
    ) -> (u32, u32) {
        if self.materials_dirty {
            self.materials_dirty = false;
            for index in 0..self.materials.len() {
                let gpu = &self.materials[index];
                let bind_group =
                    self.material_bind_group(device, textures, &gpu.material, &gpu.uniform);
                self.materials[index].bind_group = bind_group;
            }
        }

        queue.write_buffer(
            &self.camera_buffer,
            0,
            bytemuck::bytes_of(&Camera3DUniform::new(scene.camera)),
        );
        queue.write_buffer(
            &self.lights_buffer,
            0,
            bytemuck::bytes_of(&LightsUniform::new(
                scene.lights,
                scene.camera.position,
                &mut self.light_order,
            )),
        );

        let frustum = scene.camera.frustum();
        let culled = collect_visible(
            &frustum,
            scene.draws,
            |id| self.meshes.get(id.0 as usize).map(|m| m.bounds),
            self.materials.len(),
            &mut self.visible,
        );
        self.visible.sort_unstable_by_key(|v| (v.mirrored, v.key));

        self.instances.clear();
        self.batches.clear();
        for (i, item) in self.visible.iter().enumerate() {
            self.instances.push(item.instance);
            let index = u32::try_from(i).unwrap_or(u32::MAX);
            let (material, mesh) = split_key(item.key);
            match self.batches.last_mut() {
                Some(batch)
                    if batch.mirrored == item.mirrored
                        && batch.material == material
                        && batch.mesh == mesh =>
                {
                    batch.instances.end = index + 1;
                }
                _ => self.batches.push(Batch {
                    mirrored: item.mirrored,
                    material,
                    mesh,
                    instances: index..index + 1,
                }),
            }
        }

        if self.instances.len() > self.instance_capacity {
            self.instance_capacity = self.instances.len().next_power_of_two();
            self.instance_buffer = create_instance_buffer(device, self.instance_capacity);
        }
        if !self.instances.is_empty() {
            queue.write_buffer(
                &self.instance_buffer,
                0,
                bytemuck::cast_slice(&self.instances),
            );
        }
        let drawn = u32::try_from(self.instances.len()).unwrap_or(u32::MAX);
        (drawn, culled)
    }

    /// Clears colour and depth and draws the prepared batches. Returns the draw call count.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        clear_color: wgpu::Color,
    ) -> u32 {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Main 3D Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if self.batches.is_empty() {
            return 0;
        }
        pass.set_bind_group(0, &self.frame_bind_group, &[]);
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        let mut draw_calls = 0;
        let (mut bound_material, mut bound_mesh) = (u32::MAX, u32::MAX);
        let mut bound_mirrored = None;
        for batch in &self.batches {
            if bound_mirrored != Some(batch.mirrored) {
                pass.set_pipeline(if batch.mirrored {
                    &self.pipelines.mirrored
                } else {
                    &self.pipelines.normal
                });
                bound_mirrored = Some(batch.mirrored);
            }
            if batch.material != bound_material {
                pass.set_bind_group(1, &self.materials[batch.material as usize].bind_group, &[]);
                bound_material = batch.material;
            }
            let mesh = &self.meshes[batch.mesh as usize];
            if batch.mesh != bound_mesh {
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                bound_mesh = batch.mesh;
            }
            pass.draw_indexed(0..mesh.index_count, 0, batch.instances.clone());
            draw_calls += 1;
        }
        draw_calls
    }
}

const fn sort_key(material: MaterialId, mesh: MeshId) -> u64 {
    ((material.0 as u64) << 32) | mesh.0 as u64
}

#[allow(clippy::cast_possible_truncation)] // Each half was a u32.
const fn split_key(key: u64) -> (u32, u32) {
    ((key >> 32) as u32, key as u32)
}

/// Fills `visible` with the draws whose world bounds intersect `frustum`, skipping draws
/// with unknown meshes or materials. Returns how many were culled.
fn collect_visible(
    frustum: &Frustum,
    draws: &[MeshDraw],
    bounds: impl Fn(MeshId) -> Option<BoundingSphere>,
    material_count: usize,
    visible: &mut Vec<Visible>,
) -> u32 {
    visible.clear();
    let mut culled = 0;
    for draw in draws {
        let Some(local) = bounds(draw.mesh) else {
            continue;
        };
        if draw.material.0 as usize >= material_count {
            continue;
        }
        if !frustum.intersects_sphere(&local.transformed(&draw.transform)) {
            culled += 1;
            continue;
        }
        visible.push(Visible {
            mirrored: is_mirroring(&draw.transform),
            key: sort_key(draw.material, draw.mesh),
            instance: InstanceRaw::new(&draw.transform),
        });
    }
    culled
}

/// Whether `transform` turns the mesh inside out (a negative determinant), which reverses
/// the winding of its triangles on screen.
fn is_mirroring(transform: &Mat4) -> bool {
    Mat3::from_mat4(*transform).determinant() < 0.0
}

/// Checks every texture `material` names exists, and warns when one is in the wrong colour
/// space (an sRGB normal map, say), which would light it wrongly.
fn check_textures(material: &Material, textures: &[Texture2D]) -> Result<(), String> {
    for (id, expected, role) in material.textures() {
        let Some(id) = id else { continue };
        let texture = textures
            .get(id.0 as usize)
            .ok_or_else(|| format!("Unknown texture {id:?}"))?;
        if texture.color_space != expected {
            log::warn!(
                "The {role} texture {id:?} is {:?}, but {role} textures should be {expected:?}",
                texture.color_space
            );
        }
    }
    Ok(())
}

/// `@group(1)`: the material uniform, its sampler and five textures.
fn material_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            multisampled: false,
            view_dimension: wgpu::TextureViewDimension::D2,
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Material Bind Group Layout"),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::FRAGMENT),
            texture_entry(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            texture_entry(3),
            texture_entry(4),
            texture_entry(5),
            texture_entry(6),
        ],
    })
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn upload_mesh(device: &wgpu::Device, data: &MeshData) -> Result<GpuMesh, String> {
    data.validate().map_err(|e| format!("Invalid mesh: {e}"))?;
    let vertices: Vec<Vertex3D> = data.vertices();
    let index_count =
        u32::try_from(data.indices.len()).map_err(|_| "Too many indices".to_owned())?;
    Ok(GpuMesh {
        vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Mesh Vertices"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        }),
        indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Mesh Indices"),
            contents: bytemuck::cast_slice(&data.indices),
            usage: wgpu::BufferUsages::INDEX,
        }),
        index_count,
        bounds: data.bounding_sphere(),
        data: data.clone(),
    })
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Mesh Instances"),
        size: (capacity * std::mem::size_of::<InstanceRaw>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_depth_view(device: &wgpu::Device, [width, height]: [u32; 2]) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("Depth Buffer"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// A 1×1 texture of one `pixel`.
fn pixel_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    color_space: ColorSpace,
    pixel: [u8; 4],
    label: &str,
) -> wgpu::TextureView {
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: color_space.rgba8_format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &pixel,
        )
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// The mesh pipeline for each winding.
struct Pipelines {
    /// Counter-clockwise front faces.
    normal: wgpu::RenderPipeline,
    /// Clockwise front faces, for mirroring transforms.
    mirrored: wgpu::RenderPipeline,
}

impl Pipelines {
    /// Compiles the mesh shader and both pipelines inside a validation error scope; errors
    /// are logged with line and column (NFR-5.5).
    fn compile(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        color_format: wgpu::TextureFormat,
        wgsl: &str,
    ) -> Result<Self, String> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Mesh3D WGSL Shader"),
            source: wgpu::ShaderSource::Wgsl(wgsl.into()),
        });
        let diagnostics =
            crate::compilation_errors(&pollster::block_on(shader.get_compilation_info()));
        let pipelines = Self {
            normal: create_pipeline(device, layout, &shader, color_format, wgpu::FrontFace::Ccw),
            mirrored: create_pipeline(device, layout, &shader, color_format, wgpu::FrontFace::Cw),
        };
        if let Some(err) = pollster::block_on(scope.pop()) {
            let detail = diagnostics.unwrap_or_else(|| err.to_string());
            log::error!("WGSL shader/pipeline error:\n{detail}");
            return Err(format!("WGSL compilation failed: {detail}"));
        }
        Ok(pipelines)
    }
}

fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    color_format: wgpu::TextureFormat,
    front_face: wgpu::FrontFace,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Mesh3D Render Pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(Vertex3D::layout()), Some(InstanceRaw::layout())],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        // FR-6.5: hardware back-face culling. Meshes wind front faces counter-clockwise;
        // a mirroring transform turns that clockwise on screen.
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face,
            cull_mode: Some(wgpu::Face::Back),
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        },
        // FR-6.2: nearer fragments win; depth is written.
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_core::math::{Quat, Vec3};

    fn frustum() -> Frustum {
        let mut camera = Camera3D::looking_at(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO);
        camera.resize(800, 600);
        camera.frustum()
    }

    #[test]
    fn visible_draws_are_culled_and_keyed() {
        let unit = BoundingSphere {
            center: Vec3::ZERO,
            radius: 1.0,
        };
        let draw = |mesh, material, x| MeshDraw {
            mesh: MeshId(mesh),
            material: MaterialId(material),
            transform: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
        };
        let draws = [
            draw(1, 0, 0.0),
            draw(0, 1, 1.0),
            draw(0, 0, 500.0), // Far off to the side: culled.
            draw(7, 0, 0.0),   // Unknown mesh: skipped, not counted as culled.
            draw(0, 9, 0.0),   // Unknown material: skipped.
            draw(0, 0, -1.0),
        ];
        let mut visible = Vec::new();
        let culled = collect_visible(
            &frustum(),
            &draws,
            |id| (id.0 < 2).then_some(unit),
            2,
            &mut visible,
        );
        assert_eq!(culled, 1);
        assert_eq!(visible.len(), 3);
        visible.sort_unstable_by_key(|v| v.key);
        let keys: Vec<_> = visible.iter().map(|v| split_key(v.key)).collect();
        assert_eq!(keys, [(0, 0), (0, 1), (1, 0)]);
        // The second (0, 0) draw is the one at x = −1.
        assert!((visible[0].instance.model[3][0] + 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn instance_normals_undo_non_uniform_scale() {
        let model = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 1.0, 1.0),
            Quat::from_rotation_z(0.3),
            Vec3::new(5.0, 0.0, 0.0),
        );
        let raw = InstanceRaw::new(&model);
        let normal_matrix = Mat3::from_cols_array_2d(&raw.normal);
        // A surface along the stretched axis: its tangent and normal stay perpendicular.
        let tangent = Mat3::from_mat4(model) * Vec3::new(1.0, 1.0, 0.0);
        let normal = normal_matrix * Vec3::new(1.0, -1.0, 0.0);
        assert!(tangent.dot(normal).abs() < 1e-5);

        let flat = InstanceRaw::new(&Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)));
        assert!(flat.normal.iter().flatten().all(|v| v.is_finite()));
    }

    /// NFR-5.3: the CPU side of a frame (sprite batching; 3D culling, sorting and light
    /// packing) allocates nothing once its buffers have grown. `allocation-counter` is this
    /// test binary's global allocator and counts per thread.
    #[test]
    #[allow(clippy::cast_precision_loss)] // Small counts.
    fn steady_cpu_frame_work_does_not_allocate() {
        use crate::batch::{Sprite, SpriteBatcher};
        use crate::light::{Lights, LightsUniform, PointLight};
        use strata_core::math::Vec2;

        let mut batcher = SpriteBatcher::new(10_000);
        let sprites: Vec<Sprite> = (0..10_000)
            .map(|i| {
                let mut sprite =
                    Sprite::new(TextureId(i % 7), Vec2::new(i as f32, 0.0), Vec2::splat(8.0));
                sprite.layer = i32::try_from(i % 3).unwrap();
                sprite.z = (i % 11) as f32;
                sprite
            })
            .collect();
        let bounds = BoundingSphere {
            center: Vec3::ZERO,
            radius: 1.0,
        };
        let draws: Vec<MeshDraw> = (0..2_000)
            .map(|i| MeshDraw {
                mesh: MeshId(i % 4),
                material: MaterialId(i % 6),
                transform: Mat4::from_translation(Vec3::new((i % 40) as f32 - 20.0, 0.0, 0.0))
                    * Mat4::from_scale(Vec3::new(if i % 9 == 0 { -1.0 } else { 1.0 }, 1.0, 1.0)),
            })
            .collect();
        let lights = Lights {
            point: (0..40)
                .map(|i| PointLight {
                    position: Vec3::new(i as f32, 1.0, 0.0),
                    ..PointLight::default()
                })
                .collect(),
            ..Lights::sun()
        };
        let frustum = frustum();
        let (mut visible, mut order) = (Vec::new(), Vec::new());
        let mut frame = || {
            batcher.begin();
            for sprite in &sprites {
                batcher.draw(*sprite);
            }
            std::hint::black_box(batcher.prepare());
            collect_visible(&frustum, &draws, |_| Some(bounds), 6, &mut visible);
            visible.sort_unstable_by_key(|v| (v.mirrored, v.key));
            std::hint::black_box(LightsUniform::new(&lights, Vec3::ZERO, &mut order));
        };
        for _ in 0..3 {
            frame();
        }
        let info = allocation_counter::measure(|| {
            for _ in 0..10 {
                frame();
            }
        });
        assert_eq!(info.count_total, 0, "{} bytes", info.bytes_total);
    }

    #[test]
    fn mirroring_transforms_are_detected() {
        assert!(!is_mirroring(&Mat4::IDENTITY));
        assert!(is_mirroring(&Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0))));
        // Two mirrors make a rotation.
        assert!(!is_mirroring(&Mat4::from_scale(Vec3::new(-1.0, -1.0, 1.0))));
        assert!(!is_mirroring(&Mat4::from_quat(Quat::from_rotation_x(2.0))));
    }

    /// The size naga gives the struct `name` in `module`.
    fn struct_size(module: &naga::Module, name: &str) -> u32 {
        module
            .types
            .iter()
            .find(|(_, ty)| ty.name.as_deref() == Some(name))
            .map_or_else(
                || panic!("no struct {name}"),
                |(_, ty)| ty.inner.size(module.to_ctx()),
            )
    }

    #[test]
    fn the_mesh_shader_is_valid_and_matches_the_uniforms() {
        let module = naga::front::wgsl::parse_str(MESH_SHADER)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(MESH_SHADER)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(MESH_SHADER)));
        let size = |n| struct_size(&module, n) as usize;
        assert_eq!(size("Camera"), std::mem::size_of::<Camera3DUniform>());
        assert_eq!(size("Lights"), std::mem::size_of::<LightsUniform>());
        assert_eq!(size("Material"), std::mem::size_of::<MaterialUniform>());
        let entry_points: Vec<_> = module
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(entry_points, ["vs_main", "fs_main"]);
    }

    #[test]
    fn materials_name_their_textures_colour_spaces() {
        let material = Material {
            normal_texture: Some(TextureId(2)),
            ..Material::textured(TextureId(1))
        };
        let used: Vec<_> = material
            .textures()
            .into_iter()
            .filter_map(|(id, space, _)| id.map(|id| (id, space)))
            .collect();
        assert_eq!(
            used,
            [
                (TextureId(1), ColorSpace::Srgb),
                (TextureId(2), ColorSpace::Linear)
            ]
        );
        let uniform = MaterialUniform::new(
            &Material::color([0.5; 4])
                .with_metallic_roughness(1.0, 0.25)
                .with_emissive([2.0, 0.0, 0.0]),
        );
        assert_eq!(uniform.params, [1.0, 0.25, 1.0, 1.0]);
        assert_eq!(uniform.emissive, [2.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn layouts_match_the_shader() {
        assert_eq!(std::mem::size_of::<InstanceRaw>(), 100);
        assert_eq!(std::mem::size_of::<Vertex3D>(), 48);
        assert_eq!(sort_key(MaterialId(3), MeshId(4)), (3 << 32) | 4);
        assert_eq!(
            split_key(sort_key(MaterialId(u32::MAX), MeshId(1))),
            (u32::MAX, 1)
        );
    }

    /// Renders on a real GPU (a software one such as lavapipe will do) and reads the pixels
    /// back. Skipped when there is no adapter, as on most CI runners.
    mod gpu {
        use super::*;
        use crate::light::{AmbientLight, DirectionalLight, Lights};
        use crate::texture::Rgba8Image;

        const SIZE: u32 = 64;
        const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

        fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
            let instance =
                wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                }))
                .ok()?;
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
        }

        struct Harness {
            device: wgpu::Device,
            queue: wgpu::Queue,
            renderer: Renderer3D,
            textures: Vec<Texture2D>,
            target: wgpu::Texture,
        }

        impl Harness {
            fn new() -> Option<Self> {
                let Some((device, queue)) = device() else {
                    eprintln!("No GPU adapter; skipping");
                    return None;
                };
                let renderer = Renderer3D::new(&device, &queue, FORMAT, [SIZE; 2]).unwrap();
                let target = device.create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width: SIZE,
                        height: SIZE,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                Some(Self {
                    device,
                    queue,
                    renderer,
                    textures: Vec::new(),
                    target,
                })
            }

            fn linear_texture(&mut self, pixel: [u8; 4]) -> TextureId {
                let id = TextureId(u32::try_from(self.textures.len()).unwrap());
                let layout = Texture2D::bind_group_layout(&self.device);
                let texture = Texture2D::from_rgba8_in(
                    &self.device,
                    &self.queue,
                    &layout,
                    id,
                    Rgba8Image {
                        width: 1,
                        height: 1,
                        pixels: &pixel,
                    },
                    SamplerFilter::Nearest,
                    ColorSpace::Linear,
                    None,
                )
                .unwrap();
                self.textures.push(texture);
                id
            }

            /// Draws `draws` and returns the frame as RGBA8 rows.
            fn render(
                &mut self,
                camera: &Camera3D,
                draws: &[MeshDraw],
                lights: &Lights,
            ) -> Vec<u8> {
                let mut camera = camera.clone();
                camera.resize(SIZE, SIZE);
                let scene = Scene3D {
                    camera: &camera,
                    draws,
                    lights,
                };
                self.renderer
                    .prepare(&self.device, &self.queue, &self.textures, &scene);
                let view = self
                    .target
                    .create_view(&wgpu::TextureViewDescriptor::default());
                let mut encoder = self
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                self.renderer.draw(&mut encoder, &view, wgpu::Color::BLACK);
                let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: u64::from(SIZE * SIZE * 4),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                encoder.copy_texture_to_buffer(
                    self.target.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &readback,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            // 64 px × 4 bytes is already a multiple of 256.
                            bytes_per_row: Some(SIZE * 4),
                            rows_per_image: Some(SIZE),
                        },
                    },
                    wgpu::Extent3d {
                        width: SIZE,
                        height: SIZE,
                        depth_or_array_layers: 1,
                    },
                );
                self.queue.submit([encoder.finish()]);
                readback
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, |r| r.unwrap());
                self.device
                    .poll(wgpu::PollType::wait_indefinitely())
                    .unwrap();
                readback.slice(..).get_mapped_range().unwrap().to_vec()
            }
        }

        /// The red channel at `(x, y)`.
        fn red(pixels: &[u8], x: u32, y: u32) -> u8 {
            pixels[((y * SIZE + x) * 4) as usize]
        }

        /// Light travelling along `direction`, and nothing else.
        fn only(direction: Vec3) -> Lights {
            Lights {
                ambient: AmbientLight::NONE,
                directional: vec![DirectionalLight {
                    direction,
                    ..DirectionalLight::default()
                }],
                point: Vec::new(),
            }
        }

        #[test]
        fn a_sphere_is_lit_on_the_side_facing_the_light() {
            let Some(mut gpu) = Harness::new() else {
                return;
            };
            let sphere = gpu
                .renderer
                .create_mesh(&gpu.device, &MeshData::uv_sphere(1.0, 32, 16))
                .unwrap();
            let white = gpu
                .renderer
                .create_material(&gpu.device, &gpu.textures, Material::default())
                .unwrap();
            let camera = Camera3D::looking_at(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
            let draw = MeshDraw {
                mesh: sphere,
                material: white,
                transform: Mat4::IDENTITY,
            };
            // Light travelling along −X comes from the right of the view.
            let pixels = gpu.render(&camera, &[draw], &only(Vec3::NEG_X));
            let (right, left) = (red(&pixels, 40, 32), red(&pixels, 24, 32));
            assert!(right > 150 && left < 10, "right {right}, left {left}");
        }

        #[test]
        fn mirrored_meshes_keep_their_front_faces() {
            let Some(mut gpu) = Harness::new() else {
                return;
            };
            let plane = gpu
                .renderer
                .create_mesh(&gpu.device, &MeshData::plane(4.0, 1, 1.0))
                .unwrap();
            let white = gpu
                .renderer
                .create_material(&gpu.device, &gpu.textures, Material::default())
                .unwrap();
            let camera = Camera3D::looking_at(Vec3::new(0.0, 3.0, 0.5), Vec3::ZERO);
            // Mirroring in x leaves an upward-facing plane facing up: it must stay visible,
            // drawn with the clockwise pipeline. Mirroring in y turns it face down.
            for (scale, visible) in [
                (Vec3::new(-1.0, 1.0, 1.0), true),
                (Vec3::new(1.0, -1.0, 1.0), false),
            ] {
                let draw = MeshDraw {
                    mesh: plane,
                    material: white,
                    transform: Mat4::from_scale(scale),
                };
                let pixels = gpu.render(&camera, &[draw], &only(Vec3::NEG_Y));
                let centre = red(&pixels, 32, 32);
                assert_eq!(centre > 150, visible, "{scale}: {centre}");
            }
        }

        #[test]
        fn normal_maps_tilt_along_the_tangent_and_up_the_image() {
            let Some(mut gpu) = Harness::new() else {
                return;
            };
            let plane = gpu
                .renderer
                .create_mesh(&gpu.device, &MeshData::plane(4.0, 1, 1.0))
                .unwrap();
            let camera = Camera3D::looking_at(Vec3::new(0.0, 3.0, 0.5), Vec3::ZERO);
            // The plane's u runs along +X and its v along +Z, so "up the image" is −Z. A
            // normal map pointing along +u should face light from +X, and one pointing up
            // the image light from −Z. Light skimming along the flat surface leaves it dark.
            let cases = [
                ([255, 128, 128, 255], Vec3::NEG_X, true),
                ([128, 255, 128, 255], Vec3::Z, true),
                ([128, 0, 128, 255], Vec3::Z, false),
                ([128, 128, 255, 255], Vec3::NEG_X, false),
            ];
            for (pixel, direction, lit) in cases {
                let normal_map = gpu.linear_texture(pixel);
                let material = gpu
                    .renderer
                    .create_material(
                        &gpu.device,
                        &gpu.textures,
                        Material::default().with_normal_map(normal_map),
                    )
                    .unwrap();
                let draw = MeshDraw {
                    mesh: plane,
                    material,
                    transform: Mat4::IDENTITY,
                };
                let pixels = gpu.render(&camera, &[draw], &only(direction));
                let centre = red(&pixels, 32, 32);
                assert_eq!(
                    centre > 100,
                    lit,
                    "{pixel:?} lit from {direction}: {centre}"
                );
            }
        }
    }
}
