//! The 3D mesh renderer: depth buffer, meshes, materials, culling and instanced drawing
//! (FR-6.2, FR-6.3, FR-6.5).

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use strata_core::math::{Mat3, Mat4};
use wgpu::util::DeviceExt;

use crate::camera3d::{Camera3D, Camera3DUniform, Frustum};
use crate::mesh::{BoundingSphere, MeshData, MeshId, Vertex3D};
use crate::texture::{SamplerFilter, Texture2D, TextureId};

/// The depth buffer format (FR-6.2).
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Opaque handle to a material created with
/// [`RenderContext::create_material`](crate::RenderContext::create_material); a runtime id
/// like [`MeshId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct MaterialId(pub u32);

/// How a mesh surface looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Material {
    /// Linear RGBA multiplier for the base colour texture.
    pub base_color: [f32; 4],
    /// The base colour (albedo) texture; white when `None`. Sampled with repeat addressing.
    pub base_color_texture: Option<TextureId>,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            base_color: [1.0; 4],
            base_color_texture: None,
        }
    }
}

impl Material {
    /// A plain material of one colour.
    #[must_use]
    pub const fn color(base_color: [f32; 4]) -> Self {
        Self {
            base_color,
            base_color_texture: None,
        }
    }

    /// A material showing `texture`.
    #[must_use]
    pub const fn textured(texture: TextureId) -> Self {
        Self {
            base_color: [1.0; 4],
            base_color_texture: Some(texture),
        }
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

/// A visible draw, sorted by material then mesh so equal pairs become one instanced call.
#[derive(Clone, Copy)]
struct Visible {
    key: u64,
    instance: InstanceRaw,
}

/// One instanced draw call.
struct Batch {
    material: u32,
    mesh: u32,
    instances: Range<u32>,
}

/// Owns everything the 3D pass needs. Per-frame buffers keep their capacity, so a steady
/// scene allocates nothing (NFR-5.3).
pub(crate) struct Renderer3D {
    pipeline_layout: wgpu::PipelineLayout,
    pipeline: wgpu::RenderPipeline,
    camera_buffer: wgpu::Buffer,
    camera_bind_group: wgpu::BindGroup,
    material_layout: wgpu::BindGroupLayout,
    repeat_samplers: [wgpu::Sampler; 2],
    white: wgpu::TextureView,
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
        let camera_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Camera3D Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Camera3D Uniform"),
            contents: bytemuck::bytes_of(&Camera3DUniform::new(&Camera3D::default())),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Camera3D Bind Group"),
            layout: &camera_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Material Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Mesh3D Pipeline Layout"),
            bind_group_layouts: &[Some(&camera_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let pipeline = compile_pipeline(device, &pipeline_layout, color_format, MESH_SHADER)?;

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

        let white = white_texture(device, queue);
        let depth_view = create_depth_view(device, size);
        let instance_buffer = create_instance_buffer(device, INITIAL_INSTANCES);

        Ok(Self {
            pipeline_layout,
            pipeline,
            camera_buffer,
            camera_bind_group,
            material_layout,
            repeat_samplers,
            white,
            meshes: Vec::new(),
            materials: Vec::new(),
            materials_dirty: false,
            depth_view,
            instance_buffer,
            instance_capacity: INITIAL_INSTANCES,
            visible: Vec::with_capacity(INITIAL_INSTANCES),
            instances: Vec::with_capacity(INITIAL_INSTANCES),
            batches: Vec::new(),
        })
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
        self.pipeline = compile_pipeline(device, &self.pipeline_layout, color_format, wgsl)?;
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
            contents: bytemuck::bytes_of(&MaterialUniform {
                base_color: material.base_color,
            }),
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
            bytemuck::bytes_of(&MaterialUniform {
                base_color: material.base_color,
            }),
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
        let texture = material
            .base_color_texture
            .and_then(|id| textures.get(id.0 as usize));
        let (view, sampler) = texture.map_or((&self.white, &self.repeat_samplers[1]), |t| {
            let sampler = match t.filter {
                SamplerFilter::Nearest => &self.repeat_samplers[0],
                SamplerFilter::Linear => &self.repeat_samplers[1],
            };
            (&t.view, sampler)
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Material Bind Group"),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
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

        let frustum = scene.camera.frustum();
        let culled = collect_visible(
            &frustum,
            scene.draws,
            |id| self.meshes.get(id.0 as usize).map(|m| m.bounds),
            self.materials.len(),
            &mut self.visible,
        );
        self.visible.sort_unstable_by_key(|v| v.key);

        self.instances.clear();
        self.batches.clear();
        for (i, item) in self.visible.iter().enumerate() {
            self.instances.push(item.instance);
            let index = u32::try_from(i).unwrap_or(u32::MAX);
            let (material, mesh) = split_key(item.key);
            match self.batches.last_mut() {
                Some(batch) if batch.material == material && batch.mesh == mesh => {
                    batch.instances.end = index + 1;
                }
                _ => self.batches.push(Batch {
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
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.camera_bind_group, &[]);
        pass.set_vertex_buffer(1, self.instance_buffer.slice(..));
        let mut draw_calls = 0;
        let (mut bound_material, mut bound_mesh) = (u32::MAX, u32::MAX);
        for batch in &self.batches {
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
            key: sort_key(draw.material, draw.mesh),
            instance: InstanceRaw::new(&draw.transform),
        });
    }
    culled
}

fn check_textures(material: &Material, textures: &[Texture2D]) -> Result<(), String> {
    match material.base_color_texture {
        Some(id) if id.0 as usize >= textures.len() => Err(format!("Unknown texture {id:?}")),
        _ => Ok(()),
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

fn white_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("White Texture"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &[255; 4],
        )
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// Compiles the mesh shader and pipeline inside a validation error scope; errors are logged
/// with line and column (NFR-5.5).
fn compile_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    wgsl: &str,
) -> Result<wgpu::RenderPipeline, String> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Mesh3D WGSL Shader"),
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let diagnostics = crate::compilation_errors(&pollster::block_on(shader.get_compilation_info()));
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Mesh3D Render Pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[Some(Vertex3D::layout()), Some(InstanceRaw::layout())],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        // FR-6.5: hardware back-face culling of counter-clockwise front faces.
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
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
    });
    if let Some(err) = pollster::block_on(scope.pop()) {
        let detail = diagnostics.unwrap_or_else(|| err.to_string());
        log::error!("WGSL shader/pipeline error:\n{detail}");
        return Err(format!("WGSL compilation failed: {detail}"));
    }
    Ok(pipeline)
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
}
