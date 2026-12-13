#![forbid(unsafe_code)]
//! `wgpu` renderer for Strata Engine: surface management, textures, batched 2D sprites, and
//! 3D meshes with a perspective camera, depth buffer and culling.
//!
//! A frame is drawn by [`RenderContext::render_scene`]: an optional 3D pass ([`Scene3D`]:
//! meshes seen from a [`Camera3D`], depth-tested and frustum-culled), then the 2D sprites on
//! top (so sprites can serve as a HUD over a 3D scene), then an optional [`FrameOverlay`].
//!
//! Cargo features:
//!
//! - `ecs`: [`Sprite`] implements `Reflect`, and [`register_types`] adds it to a
//!   `TypeRegistry`, so sprites can be saved in scenes and edited in the inspector.
//! - `assets`: [`RenderContext::load_texture`] and [`RenderContext::load_sprite_shader`] load
//!   through `strata_assets` and re-upload the GPU resource whenever the file is reloaded
//!   (FR-5.2).

pub mod batch;
pub mod camera;
pub mod camera3d;
#[cfg(feature = "gltf")]
pub mod gltf;
#[cfg(feature = "assets")]
mod gpu_assets;
pub mod light;
pub mod mesh;
pub mod model;
mod overlay;
mod renderer3d;
pub mod texture;

pub use batch::{DrawRun, Sprite, SpriteBatcher, UvRect, Vertex2D};
pub use camera::{Camera2D, CameraGpu};
pub use camera3d::{Camera3D, Camera3DUniform, FlyController, Frustum, OrbitController};
#[cfg(feature = "gltf")]
pub use gltf::{GltfError, GltfModel};
pub use light::{
    AmbientLight, DirectionalLight, Lights, MAX_DIRECTIONAL_LIGHTS, MAX_POINT_LIGHTS, PointLight,
};
pub use mesh::{BoundingSphere, MeshData, MeshError, MeshId, Vertex3D};
pub use model::{Model, ModelId, ModelInstance, ModelPart};
pub use overlay::{FrameOverlay, OverlayTarget};
pub use renderer3d::{
    DEPTH_FORMAT, MESH_SHADER, Material, MaterialId, MeshDraw, RenderStats, Scene3D,
};
pub use texture::{ColorSpace, Rgba8Image, SamplerFilter, Texture2D, TextureId};
/// The `wgpu` version the renderer uses, for code that draws through [`FrameOverlay`].
pub use wgpu;

/// The built-in sprite shader. A replacement passed to [`RenderContext::reload_sprite_shader`]
/// must keep its entry points (`vs_main`, `fs_main`), vertex inputs and bind groups.
pub const SPRITE_SHADER: &str = include_str!("sprite_2d.wgsl");

/// Registers the reflectable render components: [`Sprite`] as `"Sprite"`, [`MeshInstance`]
/// as `"MeshInstance"`, [`ModelInstance`] as `"ModelInstance"`, [`DirectionalLight`] as
/// `"DirectionalLight"` and [`PointLight`] as `"PointLight"`.
///
/// # Errors
/// Returns a [`RegistrationError`](strata_ecs::RegistrationError) if the name or type is
/// already registered.
#[cfg(feature = "ecs")]
pub fn register_types(
    registry: &mut strata_ecs::TypeRegistry,
) -> Result<(), strata_ecs::RegistrationError> {
    registry.register::<Sprite>("Sprite")?;
    registry.register::<MeshInstance>("MeshInstance")?;
    registry.register::<ModelInstance>("ModelInstance")?;
    registry.register::<DirectionalLight>("DirectionalLight")?;
    registry.register::<PointLight>("PointLight")?;
    Ok(())
}

/// A component that draws `mesh` with `material` at the entity's `Transform3D`. Both are
/// runtime ids, valid for the meshes and materials created in this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct MeshInstance {
    /// The mesh to draw.
    pub mesh: MeshId,
    /// Its material.
    pub material: MaterialId,
}

use std::sync::{Arc, Mutex};
use wgpu::util::DeviceExt;
use winit::dpi::PhysicalSize;
use winit::window::Window;

const DEFAULT_MAX_QUADS: usize = 10_000;

/// The pixels a texture was last uploaded with, kept so that it can be uploaded again to a
/// new device after the old one is lost (NFR-5.4).
struct TextureSource {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    filter: SamplerFilter,
    color_space: ColorSpace,
    label: Option<String>,
}

impl TextureSource {
    fn new(
        image: Rgba8Image<'_>,
        filter: SamplerFilter,
        color_space: ColorSpace,
        label: Option<&str>,
    ) -> Self {
        Self {
            width: image.width,
            height: image.height,
            pixels: image.pixels.to_vec(),
            filter,
            color_space,
            label: label.map(str::to_owned),
        }
    }

    const fn image(&self) -> Rgba8Image<'_> {
        Rgba8Image {
            width: self.width,
            height: self.height,
            pixels: self.pixels.as_slice(),
        }
    }
}

/// Where frames are drawn.
enum Target {
    /// The window's surface.
    Window {
        window: Arc<Window>,
        surface: wgpu::Surface<'static>,
    },
    /// An offscreen texture, for tests that render without a window.
    #[cfg(test)]
    Offscreen(wgpu::Texture),
}

/// A texture to draw one frame into.
enum Frame {
    Surface(wgpu::SurfaceTexture),
    #[cfg(test)]
    Offscreen(wgpu::Texture),
}

impl Frame {
    const fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(frame) => &frame.texture,
            #[cfg(test)]
            Self::Offscreen(texture) => texture,
        }
    }

    fn present(self, queue: &wgpu::Queue) {
        match self {
            Self::Surface(frame) => queue.present(frame),
            #[cfg(test)]
            Self::Offscreen(_) => {}
        }
    }
}

/// What to do with a surface acquisition result (FR-1.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SurfaceAction {
    /// Render and present.
    Present,
    /// Render and present, then reconfigure the surface.
    PresentThenReconfigure,
    /// Skip the frame.
    Skip,
    /// Reconfigure the surface and skip the frame.
    ReconfigureAndSkip,
    /// Recreate and reconfigure the surface, and skip the frame.
    RecreateAndSkip,
    /// Log an error and skip the frame.
    LogErrorAndSkip,
}

/// The FR-1.5 table: how each `wgpu::CurrentSurfaceTexture` result is handled.
const fn surface_action(result: &wgpu::CurrentSurfaceTexture) -> SurfaceAction {
    match result {
        wgpu::CurrentSurfaceTexture::Success(_) => SurfaceAction::Present,
        wgpu::CurrentSurfaceTexture::Suboptimal(_) => SurfaceAction::PresentThenReconfigure,
        wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
            SurfaceAction::Skip
        }
        wgpu::CurrentSurfaceTexture::Outdated => SurfaceAction::ReconfigureAndSkip,
        wgpu::CurrentSurfaceTexture::Lost => SurfaceAction::RecreateAndSkip,
        wgpu::CurrentSurfaceTexture::Validation => SurfaceAction::LogErrorAndSkip,
    }
}

/// Everything that lives on the GPU device. When the device is lost, a new one is built in
/// one piece from the sources the [`RenderContext`] keeps (NFR-5.4).
struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// Why the device was lost, set by its device-lost callback.
    lost: Arc<Mutex<Option<String>>>,
    camera: CameraGpu,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    textures: Vec<Texture2D>,
    sprite_pipeline_layout: wgpu::PipelineLayout,
    sprite_pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_format: wgpu::IndexFormat,
    renderer3d: renderer3d::Renderer3D,
}

/// The CPU-side description of every GPU resource, from which [`Gpu::build`] creates them.
struct GpuSources<'a> {
    format: wgpu::TextureFormat,
    size: [u32; 2],
    batcher: &'a SpriteBatcher,
    sprite_shader: &'a str,
    textures: &'a [TextureSource],
    /// The 3D renderer whose meshes, materials and shader to recreate, if any.
    renderer3d: Option<&'a renderer3d::Renderer3D>,
}

impl Gpu {
    /// Creates every resource on `device`. A replaced shader that does not compile there
    /// falls back to the built-in one, with a warning.
    fn build(
        device: wgpu::Device,
        queue: wgpu::Queue,
        sources: &GpuSources<'_>,
    ) -> Result<Self, String> {
        let lost = watch_for_loss(&device);
        let [width, height] = sources.size;
        let camera_layout = CameraGpu::bind_group_layout(&device);
        let texture_bind_group_layout = Texture2D::bind_group_layout(&device);
        let camera = CameraGpu::new(&device, &camera_layout, &Camera2D::new(width, height));

        let sprite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Sprite2D Pipeline Layout"),
                bind_group_layouts: &[Some(&camera_layout), Some(&texture_bind_group_layout)],
                immediate_size: 0,
            });
        let sprite_pipeline = match RenderContext::compile_sprite_pipeline(
            &device,
            &sprite_pipeline_layout,
            sources.format,
            sources.sprite_shader,
        ) {
            Ok(pipeline) => pipeline,
            Err(_) if sources.sprite_shader != SPRITE_SHADER => {
                log::warn!("The replaced sprite shader does not compile; using the built-in one");
                RenderContext::compile_sprite_pipeline(
                    &device,
                    &sprite_pipeline_layout,
                    sources.format,
                    SPRITE_SHADER,
                )?
            }
            Err(e) => return Err(e),
        };

        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Sprite2D Dynamic Vertex Buffer"),
            size: (sources.batcher.max_quads() * 4 * std::mem::size_of::<Vertex2D>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (index_buffer, index_format) =
            RenderContext::create_static_index_buffer(&device, sources.batcher);

        let textures = sources
            .textures
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let id = TextureId(u32::try_from(index).map_err(|_| "Texture limit exceeded")?);
                Texture2D::from_rgba8_in(
                    &device,
                    &queue,
                    &texture_bind_group_layout,
                    id,
                    source.image(),
                    source.filter,
                    source.color_space,
                    source.label.as_deref(),
                )
            })
            .collect::<Result<Vec<_>, String>>()?;

        let renderer3d = match sources.renderer3d {
            Some(old) => old.rebuild(&device, &queue, sources.format, sources.size, &textures)?,
            None => renderer3d::Renderer3D::new(&device, &queue, sources.format, sources.size)?,
        };

        Ok(Self {
            device,
            queue,
            lost,
            camera,
            texture_bind_group_layout,
            textures,
            sprite_pipeline_layout,
            sprite_pipeline,
            vertex_buffer,
            index_buffer,
            index_format,
            renderer3d,
        })
    }

    /// Why the device was lost, if it was. Polls the device without waiting, since `wgpu`
    /// runs the device-lost callback while polling.
    fn lost(&self) -> Option<String> {
        // A poll error is itself a sign of loss, which the callback reports.
        let _ = self.device.poll(wgpu::PollType::Poll);
        self.lost.lock().ok().and_then(|reason| reason.clone())
    }
}

/// Records the reason in the returned slot when `device` is lost. The callback only records
/// it, so a device dropped on purpose logs nothing; `render_scene` reports and recovers.
fn watch_for_loss(device: &wgpu::Device) -> Arc<Mutex<Option<String>>> {
    let lost = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&lost);
    device.set_device_lost_callback(move |reason, message| {
        if let Ok(mut slot) = slot.lock() {
            let message = message.trim();
            *slot = Some(if message.is_empty() {
                format!("{reason:?}")
            } else {
                format!("{reason:?}: {message}")
            });
        }
    });
    lost
}

/// Requests an adapter for `surface` (any adapter without one) and a device on it.
async fn request_device(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), String> {
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        })
        .await
        .map_err(|e| format!("No suitable GPU adapter found: {e}"))?;
    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default())
        .await
        .map_err(|e| format!("Failed to request device: {e}"))?;
    Ok((adapter, device, queue))
}

/// Encapsulates the `wgpu` instance, device, queue, swapchain, and 2D sprite rendering pipeline.
///
/// If the GPU device is lost (a driver reset, an unplugged GPU), the next frame creates a new
/// device and uploads every texture, mesh, material and shader again under the same ids
/// (NFR-5.4). To do so the context keeps a CPU copy of each texture's pixels and each mesh's
/// data. Code that creates its own GPU resources from [`RenderContext::device`] should
/// recreate them when [`RenderContext::device_generation`] changes.
pub struct RenderContext {
    instance: wgpu::Instance,
    target: Target,
    config: wgpu::SurfaceConfiguration,
    size: PhysicalSize<u32>,
    gpu: Gpu,
    batcher: SpriteBatcher,
    texture_sources: Vec<TextureSource>,
    /// The source of the current sprite pipeline.
    sprite_shader: String,
    /// Incremented whenever the device is recreated.
    device_generation: u64,
    /// Whether the last attempt to recreate a lost device failed (to log it only once).
    recovery_failed: bool,
    last_stats: RenderStats,
    /// `false` until the surface has been configured successfully for the current size.
    surface_configured: bool,
    #[cfg(feature = "assets")]
    gpu_assets: gpu_assets::GpuAssets,
}

impl RenderContext {
    /// Initializes `wgpu` asynchronously and compiles the 2D sprite pipeline.
    ///
    /// # Errors
    /// Returns an error string if surface creation, adapter selection, device creation,
    /// or WGSL shader compilation fails.
    pub async fn new(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();

        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::all();
        let instance = wgpu::Instance::new(desc);

        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(|e| format!("Failed to create surface: {e}"))?;

        let (adapter, device, queue) = request_device(&instance, Some(&surface)).await?;

        let config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| "Surface is incompatible with selected GPU adapter".to_string())?;

        let mut context = Self::with_device(
            instance,
            Target::Window { window, surface },
            config,
            size,
            device,
            queue,
        )?;
        context.reconfigure_surface();
        Ok(context)
    }

    /// A context drawing into an offscreen texture, for tests that render on a GPU. `None`
    /// when there is no adapter.
    #[cfg(test)]
    pub(crate) fn new_offscreen(width: u32, height: u32) -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let (_, device, queue) = pollster::block_on(request_device(&instance, None)).ok()?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
        };
        let target = Target::Offscreen(offscreen_texture(&device, &config));
        Self::with_device(
            instance,
            target,
            config,
            PhysicalSize::new(width, height),
            device,
            queue,
        )
        .ok()
    }

    fn with_device(
        instance: wgpu::Instance,
        target: Target,
        config: wgpu::SurfaceConfiguration,
        size: PhysicalSize<u32>,
        device: wgpu::Device,
        queue: wgpu::Queue,
    ) -> Result<Self, String> {
        let batcher = SpriteBatcher::new(DEFAULT_MAX_QUADS);
        let gpu = Gpu::build(
            device,
            queue,
            &GpuSources {
                format: config.format,
                size: [size.width.max(1), size.height.max(1)],
                batcher: &batcher,
                sprite_shader: SPRITE_SHADER,
                textures: &[],
                renderer3d: None,
            },
        )?;
        Ok(Self {
            instance,
            target,
            config,
            size,
            gpu,
            batcher,
            texture_sources: Vec::new(),
            sprite_shader: SPRITE_SHADER.to_owned(),
            device_generation: 0,
            recovery_failed: false,
            last_stats: RenderStats::default(),
            surface_configured: false,
            #[cfg(feature = "assets")]
            gpu_assets: gpu_assets::GpuAssets::default(),
        })
    }

    /// Compiles the WGSL shader and pipeline inside `wgpu` validation error scope (SRS NFR-5.5).
    fn compile_sprite_pipeline(
        device: &wgpu::Device,
        pipeline_layout: &wgpu::PipelineLayout,
        surface_format: wgpu::TextureFormat,
        wgsl_source: &str,
    ) -> Result<wgpu::RenderPipeline, String> {
        let error_scope = device.push_error_scope(wgpu::ErrorFilter::Validation);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Sprite2D WGSL Shader"),
            source: wgpu::ShaderSource::Wgsl(wgsl_source.into()),
        });
        // The validation error only says that parsing failed; the messages with their source
        // locations are in the compilation info.
        let diagnostics = compilation_errors(&pollster::block_on(shader.get_compilation_info()));

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Sprite2D Render Pipeline"),
            layout: Some(pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(Vertex2D::layout())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        if let Some(err) = pollster::block_on(error_scope.pop()) {
            let detail = diagnostics.unwrap_or_else(|| err.to_string());
            log::error!("WGSL shader/pipeline error:\n{detail}");
            return Err(format!("WGSL compilation failed: {detail}"));
        }

        Ok(pipeline)
    }

    fn create_static_index_buffer(
        device: &wgpu::Device,
        batcher: &SpriteBatcher,
    ) -> (wgpu::Buffer, wgpu::IndexFormat) {
        let max_quads = batcher.max_quads();
        if batcher.uses_u32_indices() {
            let mut indices = Vec::with_capacity(max_quads * 6);
            for i in 0..u32::try_from(max_quads).unwrap_or(u32::MAX) {
                let base = i * 4;
                indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 3, base]);
            }
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Sprite2D Static Index Buffer (u32)"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            (buf, wgpu::IndexFormat::Uint32)
        } else {
            let mut indices = Vec::with_capacity(max_quads * 6);
            for i in 0..u16::try_from(max_quads).unwrap_or(u16::MAX) {
                let base = i * 4;
                indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 3, base]);
            }
            let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Sprite2D Static Index Buffer (u16)"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            (buf, wgpu::IndexFormat::Uint16)
        }
    }

    /// Uploads `image` as a new texture and keeps its pixels for device recovery.
    fn add_texture(
        &mut self,
        image: Rgba8Image<'_>,
        filter: SamplerFilter,
        color_space: ColorSpace,
        label: Option<&str>,
    ) -> Result<TextureId, String> {
        let id = self.next_texture_id()?;
        let tex = Texture2D::from_rgba8_in(
            &self.gpu.device,
            &self.gpu.queue,
            &self.gpu.texture_bind_group_layout,
            id,
            image,
            filter,
            color_space,
            label,
        )?;
        self.gpu.textures.push(tex);
        self.texture_sources
            .push(TextureSource::new(image, filter, color_space, label));
        Ok(id)
    }

    /// Registers a raw RGBA8 texture and returns its [`TextureId`].
    ///
    /// # Errors
    /// Returns an error string if the pixel data is invalid (see [`Texture2D::from_rgba8`])
    /// or the texture count would overflow `u32`.
    pub fn create_texture_rgba8(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: SamplerFilter,
        label: Option<&str>,
    ) -> Result<TextureId, String> {
        let image = Rgba8Image {
            width,
            height,
            pixels: rgba,
        };
        self.add_texture(image, filter, ColorSpace::Srgb, label)
    }

    /// Registers a raw RGBA8 texture of linear data, sampled as stored rather than decoded
    /// from sRGB: normal, metallic-roughness and occlusion maps.
    ///
    /// # Errors
    /// As [`RenderContext::create_texture_rgba8`].
    pub fn create_linear_texture_rgba8(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: SamplerFilter,
        label: Option<&str>,
    ) -> Result<TextureId, String> {
        let image = Rgba8Image {
            width,
            height,
            pixels: rgba,
        };
        self.add_texture(image, filter, ColorSpace::Linear, label)
    }

    /// Decodes encoded PNG/JPEG bytes, uploads to GPU, and returns its [`TextureId`].
    ///
    /// # Errors
    /// Returns an error string if image decoding fails, the decoded image is invalid,
    /// or the texture count would overflow `u32`.
    pub fn create_texture_from_bytes(
        &mut self,
        bytes: &[u8],
        filter: SamplerFilter,
        label: Option<&str>,
    ) -> Result<TextureId, String> {
        let decoded = texture::decode_rgba8(bytes)?;
        let image = Rgba8Image {
            width: decoded.width(),
            height: decoded.height(),
            pixels: decoded.as_raw(),
        };
        self.add_texture(image, filter, ColorSpace::Srgb, label)
    }

    /// Replaces the pixels (and size) of an existing texture, keeping its [`TextureId`] and
    /// colour space, so sprites and materials that use it show the new image from the next
    /// frame on.
    ///
    /// # Errors
    /// Returns an error string if `id` is unknown or the pixel data is invalid; the old
    /// texture is then kept.
    pub fn update_texture_rgba8(
        &mut self,
        id: TextureId,
        image: Rgba8Image<'_>,
        filter: SamplerFilter,
        label: Option<&str>,
    ) -> Result<(), String> {
        let index = id.0 as usize;
        let Some(source) = self.texture_sources.get(index) else {
            return Err(format!("Unknown texture {id:?}"));
        };
        let color_space = source.color_space;
        let tex = Texture2D::from_rgba8_in(
            &self.gpu.device,
            &self.gpu.queue,
            &self.gpu.texture_bind_group_layout,
            id,
            image,
            filter,
            color_space,
            label,
        )?;
        self.gpu.textures[index] = tex;
        self.texture_sources[index] = TextureSource::new(image, filter, color_space, label);
        self.gpu.renderer3d.textures_changed();
        Ok(())
    }

    /// Recompiles the sprite pipeline from `wgsl` (see [`SPRITE_SHADER`] for the interface
    /// it must keep). Compilation errors are logged with their line and column, and the
    /// previous pipeline stays in use (NFR-5.5).
    ///
    /// # Errors
    /// Returns the compilation error message if the shader or pipeline is invalid.
    pub fn reload_sprite_shader(&mut self, wgsl: &str) -> Result<(), String> {
        let pipeline = Self::compile_sprite_pipeline(
            &self.gpu.device,
            &self.gpu.sprite_pipeline_layout,
            self.config.format,
            wgsl,
        )?;
        self.gpu.sprite_pipeline = pipeline;
        wgsl.clone_into(&mut self.sprite_shader);
        Ok(())
    }

    /// Uploads a mesh and returns its id. Fill in missing normals and tangents first if the
    /// material will need them ([`MeshData::compute_normals`],
    /// [`MeshData::generate_tangents`]).
    ///
    /// # Errors
    /// Returns an error string if the mesh is invalid ([`MeshData::validate`]).
    pub fn create_mesh(&mut self, mesh: &MeshData) -> Result<MeshId, String> {
        self.gpu.renderer3d.create_mesh(&self.gpu.device, mesh)
    }

    /// Replaces the geometry of mesh `id`, keeping its id.
    ///
    /// # Errors
    /// Returns an error string if `id` is unknown or the mesh is invalid; the old geometry
    /// is then kept.
    pub fn update_mesh(&mut self, id: MeshId, mesh: &MeshData) -> Result<(), String> {
        self.gpu.renderer3d.update_mesh(&self.gpu.device, id, mesh)
    }

    /// The object-space bounding sphere of mesh `id`.
    #[must_use]
    pub fn mesh_bounds(&self, id: MeshId) -> Option<BoundingSphere> {
        self.gpu.renderer3d.mesh_bounds(id)
    }

    /// Creates a material and returns its id.
    ///
    /// # Errors
    /// Returns an error string if a texture it names does not exist.
    pub fn create_material(&mut self, material: Material) -> Result<MaterialId, String> {
        self.gpu
            .renderer3d
            .create_material(&self.gpu.device, &self.gpu.textures, material)
    }

    /// Changes material `id`; meshes using it show the change from the next frame on.
    ///
    /// # Errors
    /// Returns an error string if `id` or a texture it names is unknown.
    pub fn update_material(&mut self, id: MaterialId, material: Material) -> Result<(), String> {
        let gpu = &mut self.gpu;
        gpu.renderer3d
            .update_material(&gpu.device, &gpu.queue, &gpu.textures, id, material)
    }

    /// The current settings of material `id`.
    #[must_use]
    pub fn material(&self, id: MaterialId) -> Option<Material> {
        self.gpu.renderer3d.material(id)
    }

    /// Uploads a loaded glTF scene (its images, materials and meshes) and returns it as a
    /// [`Model`], its node hierarchy flattened into one part per primitive. Draw it with
    /// [`Model::draws`].
    ///
    /// # Errors
    /// Returns an error string if a mesh, texture or material cannot be created. What was
    /// uploaded before the error stays on the GPU.
    #[cfg(feature = "gltf")]
    pub fn create_model(&mut self, model: &GltfModel) -> Result<Model, String> {
        gltf::upload(self, model)
    }

    /// Recompiles the 3D mesh pipeline from `wgsl` (see [`MESH_SHADER`] for the interface it
    /// must keep). Errors are logged with their line and column, and the previous pipeline
    /// stays in use (NFR-5.5).
    ///
    /// # Errors
    /// Returns the compilation error message if the shader or pipeline is invalid.
    pub fn reload_mesh_shader(&mut self, wgsl: &str) -> Result<(), String> {
        self.gpu
            .renderer3d
            .reload_shader(&self.gpu.device, self.config.format, wgsl)
    }

    /// The GPU device, for code that renders through a [`FrameOverlay`]. It changes when a
    /// lost device is recreated; see [`RenderContext::device_generation`].
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.gpu.device
    }

    /// The GPU queue, for code that renders through a [`FrameOverlay`].
    #[must_use]
    pub const fn queue(&self) -> &wgpu::Queue {
        &self.gpu.queue
    }

    /// Counts how many times the GPU device has been recreated after being lost (NFR-5.4),
    /// starting at 0. Resources made directly on [`RenderContext::device`] belong to one
    /// generation and must be recreated when it changes.
    #[must_use]
    pub const fn device_generation(&self) -> u64 {
        self.device_generation
    }

    /// The colour format of the window surface.
    #[must_use]
    pub const fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    fn next_texture_id(&self) -> Result<TextureId, String> {
        u32::try_from(self.texture_sources.len())
            .map(TextureId)
            .map_err(|_| "Texture limit exceeded".to_string())
    }

    /// Returns the number of GPU `draw_indexed` calls issued during the previous frame.
    #[must_use]
    pub const fn last_draw_calls(&self) -> u32 {
        self.last_stats.draw_calls
    }

    /// Draw calls and culling counts from the previous frame.
    #[must_use]
    pub const fn last_stats(&self) -> RenderStats {
        self.last_stats
    }

    /// Returns the current drawable surface dimensions in physical pixels.
    #[must_use]
    pub const fn surface_size(&self) -> PhysicalSize<u32> {
        self.size
    }

    /// Reconfigures the swapchain when the OS window is resized.
    pub fn resize(&mut self, new_size: PhysicalSize<u32>) {
        self.size = new_size;
        if new_size.width > 0 && new_size.height > 0 {
            self.config.width = new_size.width;
            self.config.height = new_size.height;
            self.reconfigure_surface();
            // FR-6.2: the depth buffer always matches the surface.
            self.gpu
                .renderer3d
                .resize(&self.gpu.device, [new_size.width, new_size.height]);
        }
    }

    /// (Re)configures the surface for the current size, recording whether it succeeded.
    fn reconfigure_surface(&mut self) {
        if self.size.width == 0 || self.size.height == 0 {
            self.surface_configured = false;
            return;
        }
        self.surface_configured = match &mut self.target {
            Target::Window { surface, .. } => {
                try_configure(surface, &self.gpu.device, &self.config)
            }
            #[cfg(test)]
            Target::Offscreen(texture) => {
                if texture.width() != self.config.width || texture.height() != self.config.height {
                    *texture = offscreen_texture(&self.gpu.device, &self.config);
                }
                true
            }
        };
    }

    fn recreate_surface(&mut self) -> Result<(), String> {
        match &mut self.target {
            Target::Window { window, surface } => {
                *surface = self
                    .instance
                    .create_surface(Arc::clone(window))
                    .map_err(|e| format!("Failed to recreate lost surface: {e}"))?;
            }
            #[cfg(test)]
            Target::Offscreen(_) => {}
        }
        self.reconfigure_surface();
        Ok(())
    }

    /// Replaces a lost device with a new one and recreates every GPU resource on it, under
    /// the same ids (NFR-5.4). On failure the old, lost device stays in place.
    fn recreate_device(&mut self) -> Result<(), String> {
        let (adapter, device, queue) = match &mut self.target {
            Target::Window { window, surface } => {
                // The surface may have gone with the device; a new one costs little.
                *surface = self
                    .instance
                    .create_surface(Arc::clone(window))
                    .map_err(|e| format!("Failed to recreate the surface: {e}"))?;
                pollster::block_on(request_device(&self.instance, Some(surface)))?
            }
            #[cfg(test)]
            Target::Offscreen(_) => pollster::block_on(request_device(&self.instance, None))?,
        };
        let mut config = self.config.clone();
        match &self.target {
            Target::Window { surface, .. } => {
                let default = surface
                    .get_default_config(&adapter, config.width.max(1), config.height.max(1))
                    .ok_or("The surface is incompatible with the new GPU adapter")?;
                config.format = default.format;
                config.alpha_mode = default.alpha_mode;
                config.present_mode = default.present_mode;
            }
            #[cfg(test)]
            Target::Offscreen(_) => drop(adapter),
        }
        let gpu = Gpu::build(
            device,
            queue,
            &GpuSources {
                format: config.format,
                size: [self.size.width.max(1), self.size.height.max(1)],
                batcher: &self.batcher,
                sprite_shader: &self.sprite_shader,
                textures: &self.texture_sources,
                renderer3d: Some(&self.gpu.renderer3d),
            },
        )?;
        self.gpu = gpu;
        self.config = config;
        #[cfg(test)]
        if let Target::Offscreen(texture) = &mut self.target {
            *texture = offscreen_texture(&self.gpu.device, &self.config);
        }
        self.device_generation += 1;
        self.reconfigure_surface();
        Ok(())
    }

    /// If the device was lost, tries to recreate it and returns `true`: the frame is skipped.
    fn recover_lost_device(&mut self) -> bool {
        let Some(reason) = self.gpu.lost() else {
            return false;
        };
        if !self.recovery_failed {
            log::error!("GPU device lost ({reason}); recreating it and its resources");
        }
        match self.recreate_device() {
            Ok(()) => {
                log::info!(
                    "GPU device recreated (generation {})",
                    self.device_generation
                );
                self.recovery_failed = false;
            }
            Err(e) => {
                if !self.recovery_failed {
                    log::error!("Could not recreate the GPU device, retrying every frame: {e}");
                }
                self.recovery_failed = true;
            }
        }
        true
    }

    /// Acquires the next frame's texture and whether to reconfigure the surface after
    /// presenting it, handling every other result per FR-1.5. `None` skips the frame.
    fn acquire_frame(&mut self) -> Result<Option<(Frame, bool)>, String> {
        let result = match &self.target {
            Target::Window { surface, .. } => surface.get_current_texture(),
            #[cfg(test)]
            Target::Offscreen(texture) => {
                return Ok(Some((Frame::Offscreen(texture.clone()), false)));
            }
        };
        let action = surface_action(&result);
        match result {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Ok(Some((
                Frame::Surface(frame),
                action == SurfaceAction::PresentThenReconfigure,
            ))),
            _ => {
                match action {
                    SurfaceAction::ReconfigureAndSkip => self.reconfigure_surface(),
                    SurfaceAction::RecreateAndSkip => {
                        log::warn!("Swapchain surface lost; recreating surface...");
                        self.recreate_surface()?;
                    }
                    SurfaceAction::LogErrorAndSkip => {
                        log::error!("Surface texture acquisition raised a wgpu validation error");
                    }
                    SurfaceAction::Skip
                    | SurfaceAction::Present
                    | SurfaceAction::PresentThenReconfigure => {}
                }
                Ok(None)
            }
        }
    }

    /// Clears the screen and renders all sprites queued inside `draw_fn` using `camera`.
    ///
    /// # Errors
    /// Returns an error string if surface recovery fails.
    pub fn render_frame<F>(
        &mut self,
        clear_color: wgpu::Color,
        camera: &Camera2D,
        draw_fn: F,
    ) -> Result<(), String>
    where
        F: FnMut(&mut SpriteBatcher),
    {
        self.render_frame_with_overlay(clear_color, camera, draw_fn, None)
    }

    /// Like [`RenderContext::render_frame`], then lets `overlay` draw on top of the finished
    /// scene, in its own render pass, before the frame is presented.
    ///
    /// # Errors
    /// Returns an error string if surface recovery fails.
    pub fn render_frame_with_overlay<F>(
        &mut self,
        clear_color: wgpu::Color,
        camera: &Camera2D,
        draw_fn: F,
        overlay: Option<&mut dyn FrameOverlay>,
    ) -> Result<(), String>
    where
        F: FnMut(&mut SpriteBatcher),
    {
        self.render_scene(clear_color, None, camera, draw_fn, overlay)
    }

    /// Draws one frame: `scene` in 3D if given (cleared to `clear_color`, depth-tested,
    /// frustum-culled, instanced), then the sprites queued by `draw_fn` with `camera` on top
    /// (no depth test), then `overlay` in its own pass, and presents it.
    ///
    /// A frame in which the device turns out to have been lost is skipped while the device
    /// and every resource are recreated (NFR-5.4).
    ///
    /// # Errors
    /// Returns an error string if surface recovery fails.
    #[allow(clippy::too_many_lines)] // One frame, start to present, reads best in one place.
    pub fn render_scene<F>(
        &mut self,
        clear_color: wgpu::Color,
        scene: Option<Scene3D<'_>>,
        camera: &Camera2D,
        mut draw_fn: F,
        overlay: Option<&mut dyn FrameOverlay>,
    ) -> Result<(), String>
    where
        F: FnMut(&mut SpriteBatcher),
    {
        if self.recover_lost_device() {
            return Ok(());
        }

        #[cfg(feature = "assets")]
        self.sync_assets();

        if self.size.width == 0 || self.size.height == 0 {
            return Ok(());
        }
        if !self.surface_configured {
            // A previous configure failed (e.g. transient surface loss); retry before drawing.
            self.reconfigure_surface();
            if !self.surface_configured {
                return Ok(());
            }
        }

        let Some((output, is_suboptimal)) = self.acquire_frame()? else {
            return Ok(());
        };

        let gpu = &mut self.gpu;
        gpu.camera.update(&gpu.queue, camera);

        self.batcher.begin();
        draw_fn(&mut self.batcher);
        let (vertices, runs) = self.batcher.prepare();

        if !vertices.is_empty() {
            gpu.queue
                .write_buffer(&gpu.vertex_buffer, 0, bytemuck::cast_slice(vertices));
        }

        let view = output
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Frame Encoder"),
            });

        let mut stats = RenderStats::default();
        if let Some(scene) = &scene {
            let (drawn, culled) =
                gpu.renderer3d
                    .prepare(&gpu.device, &gpu.queue, &gpu.textures, scene);
            stats.meshes_drawn = drawn;
            stats.meshes_culled = culled;
            stats.draw_calls = gpu.renderer3d.draw(&mut encoder, &view, clear_color);
        }
        let mut draw_calls = 0;

        // Over a 3D scene the sprites draw on top of it; alone they clear the frame.
        if scene.is_none() || !runs.is_empty() {
            let load = if scene.is_some() {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(clear_color)
            };
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Main 2D Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if !runs.is_empty() {
                render_pass.set_pipeline(&gpu.sprite_pipeline);
                render_pass.set_bind_group(0, gpu.camera.bind_group(), &[]);
                render_pass.set_vertex_buffer(0, gpu.vertex_buffer.slice(..));
                render_pass.set_index_buffer(gpu.index_buffer.slice(..), gpu.index_format);

                for run in runs {
                    if let Some(tex) = gpu.textures.get(run.texture.0 as usize) {
                        render_pass.set_bind_group(1, &tex.bind_group, &[]);
                        render_pass.draw_indexed(
                            run.index_start..(run.index_start + run.index_count),
                            0,
                            0..1,
                        );
                        draw_calls += 1;
                    }
                }
            }
        }

        stats.draw_calls += draw_calls;
        self.last_stats = stats;
        if let Some(overlay) = overlay {
            overlay.draw(OverlayTarget {
                device: &gpu.device,
                queue: &gpu.queue,
                encoder: &mut encoder,
                view: &view,
                size: [self.size.width, self.size.height],
                format: self.config.format,
                device_generation: self.device_generation,
            });
        }
        gpu.queue.submit(std::iter::once(encoder.finish()));
        output.present(&gpu.queue);

        if is_suboptimal {
            self.reconfigure_surface();
        }

        Ok(())
    }

    /// Loses the device on purpose, as a driver reset would, so tests can check recovery.
    #[cfg(test)]
    pub(crate) fn lose_device(&self) {
        self.gpu.device.destroy();
    }

    /// Copies the offscreen target's pixels (RGBA8, row by row).
    #[cfg(test)]
    pub(crate) fn read_offscreen(&self) -> Vec<u8> {
        let Target::Offscreen(texture) = &self.target else {
            panic!("not an offscreen context");
        };
        texture::read_rgba8(&self.gpu.device, &self.gpu.queue, texture)
    }
}

/// A texture to render into when there is no window.
#[cfg(test)]
fn offscreen_texture(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Offscreen Target"),
        size: wgpu::Extent3d {
            width: config.width,
            height: config.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: config.format,
        usage: config.usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// The errors in `info`, one per line group, each prefixed with `line:column:` when it has a
/// location (`wgpu`'s message already quotes the source with a caret). `None` if there are
/// no errors.
fn compilation_errors(info: &wgpu::CompilationInfo) -> Option<String> {
    let errors: Vec<String> = info
        .messages
        .iter()
        .filter(|m| m.message_type == wgpu::CompilationMessageType::Error)
        .map(|m| match &m.location {
            Some(at) => format!(
                "{}:{}: {}",
                at.line_number,
                at.line_position,
                m.message.trim()
            ),
            None => m.message.trim().to_owned(),
        })
        .collect();
    (!errors.is_empty()).then(|| errors.join("\n"))
}

/// Configures `surface` inside a validation error scope so that a failure (such as a surface
/// lost mid-resize) is logged instead of reaching `wgpu`'s default fatal error handler
/// (FR-1.5 / NFR-5.4). Returns whether configuration succeeded.
fn try_configure(
    surface: &wgpu::Surface<'_>,
    device: &wgpu::Device,
    config: &wgpu::SurfaceConfiguration,
) -> bool {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    surface.configure(device, config);
    match pollster::block_on(scope.pop()) {
        None => true,
        Some(err) => {
            log::warn!("Surface configuration failed; will retry next frame: {err}");
            false
        }
    }
}

#[cfg(test)]
mod compile_tests {
    use super::compilation_errors;

    #[test]
    fn shader_errors_show_line_and_column() {
        let message = |text: &str, message_type, location| wgpu::CompilationMessage {
            message: text.into(),
            message_type,
            location,
        };
        let info = wgpu::CompilationInfo {
            messages: vec![
                message(
                    "\nunknown identifier `foo`\n",
                    wgpu::CompilationMessageType::Error,
                    Some(wgpu::SourceLocation {
                        line_number: 2,
                        line_position: 13,
                        offset: 24,
                        length: 3,
                    }),
                ),
                message(
                    "only a warning",
                    wgpu::CompilationMessageType::Warning,
                    None,
                ),
                message("no location", wgpu::CompilationMessageType::Error, None),
            ],
        };
        assert_eq!(
            compilation_errors(&info).unwrap(),
            "2:13: unknown identifier `foo`\nno location"
        );
        assert_eq!(
            compilation_errors(&wgpu::CompilationInfo { messages: vec![] }),
            None
        );
    }
}

#[cfg(all(test, feature = "ecs"))]
mod tests {
    use super::*;
    use strata_core::math::Vec2;
    use strata_ecs::{Reflect, TypeRegistry, World};

    #[test]
    fn sprites_are_reflected_and_registered() {
        let mut sprite = Sprite::new(TextureId(3), Vec2::new(1.0, 2.0), Vec2::splat(8.0));
        sprite.layer = -2;
        sprite.color = [0.5, 0.25, 1.0, 1.0];
        let value = sprite.to_value();
        assert_eq!(value.get("texture"), Some(&strata_ecs::Value::Int(3)));
        let back = Sprite::from_value(&value).unwrap();
        assert_eq!(back.to_value(), value);

        let mut registry = TypeRegistry::new();
        register_types(&mut registry).unwrap();
        let mut world = World::new();
        let entity = world.spawn((sprite,));
        let registration = registry.get("Sprite").unwrap();
        assert_eq!(registration.get(&world, entity), Some(value));
        assert!(register_types(&mut registry).is_err());
    }
}

#[cfg(test)]
mod surface_tests {
    use super::{SurfaceAction, surface_action};

    #[test]
    fn every_unavailable_surface_result_is_handled_per_fr_1_5() {
        // `Success` and `Suboptimal` carry a real surface texture and are covered by the
        // match in `acquire_frame`; the rest are skipped without panicking.
        let cases = [
            (wgpu::CurrentSurfaceTexture::Timeout, SurfaceAction::Skip),
            (wgpu::CurrentSurfaceTexture::Occluded, SurfaceAction::Skip),
            (
                wgpu::CurrentSurfaceTexture::Outdated,
                SurfaceAction::ReconfigureAndSkip,
            ),
            (
                wgpu::CurrentSurfaceTexture::Lost,
                SurfaceAction::RecreateAndSkip,
            ),
            (
                wgpu::CurrentSurfaceTexture::Validation,
                SurfaceAction::LogErrorAndSkip,
            ),
        ];
        for (result, expected) in cases {
            assert_eq!(surface_action(&result), expected);
        }
    }
}

/// Render on a real GPU (a software one such as lavapipe will do) into an offscreen target
/// and read the pixels back. Skipped when there is no adapter.
#[cfg(test)]
mod gpu_tests {
    use super::*;
    use std::sync::{Mutex, Once};
    use std::thread::ThreadId;
    use strata_core::math::{Mat4, Vec2, Vec3};

    const SIZE: u32 = 64;
    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn context() -> Option<RenderContext> {
        let context = RenderContext::new_offscreen(SIZE, SIZE);
        if context.is_none() {
            eprintln!("No GPU adapter; skipping");
        }
        context
    }

    /// A red sprite over the top-left quarter and a blue cube in the middle.
    struct Scene {
        sprite: TextureId,
        mesh: MeshId,
        material: MaterialId,
    }

    impl Scene {
        fn new(context: &mut RenderContext) -> Self {
            let sprite = context
                .create_texture_rgba8(1, 1, &RED, SamplerFilter::Nearest, Some("red"))
                .unwrap();
            let blue = context
                .create_texture_rgba8(1, 1, &BLUE, SamplerFilter::Nearest, Some("blue"))
                .unwrap();
            let mesh = context
                .create_mesh(&MeshData::cuboid(Vec3::splat(2.0)))
                .unwrap();
            let material = context.create_material(Material::textured(blue)).unwrap();
            Self {
                sprite,
                mesh,
                material,
            }
        }

        fn render(&self, context: &mut RenderContext, overlay: Option<&mut dyn FrameOverlay>) {
            let mut camera3d = Camera3D::default();
            camera3d.resize(SIZE, SIZE);
            let draws = [MeshDraw {
                mesh: self.mesh,
                material: self.material,
                transform: Mat4::IDENTITY,
            }];
            let lights = Lights::sun();
            let scene = Scene3D {
                camera: &camera3d,
                draws: &draws,
                lights: &lights,
            };
            let sprite = Sprite::new(self.sprite, Vec2::new(-16.0, 16.0), Vec2::splat(32.0));
            context
                .render_scene(
                    wgpu::Color::BLACK,
                    Some(scene),
                    &Camera2D::new(SIZE, SIZE),
                    |batcher| batcher.draw(sprite),
                    overlay,
                )
                .unwrap();
        }

        /// Renders until a frame is drawn (a frame that recovers a device is skipped).
        fn pixels(&self, context: &mut RenderContext) -> Vec<u8> {
            let generation = context.device_generation();
            self.render(context, None);
            if context.device_generation() != generation {
                self.render(context, None);
            }
            context.read_offscreen()
        }
    }

    fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
        let at = ((y * SIZE + x) * 4) as usize;
        pixels[at..at + 4].try_into().unwrap()
    }

    /// The sprite's colour: the middle of the top-left quarter.
    fn sprite_pixel(pixels: &[u8]) -> [u8; 4] {
        pixel(pixels, 8, 8)
    }

    /// The cube's colour, outside the sprite.
    fn cube_pixel(pixels: &[u8]) -> [u8; 4] {
        pixel(pixels, 40, 40)
    }

    #[test]
    fn the_scene_draws_sprites_over_meshes() {
        let Some(mut context) = context() else {
            return;
        };
        let scene = Scene::new(&mut context);
        let pixels = scene.pixels(&mut context);
        assert_eq!(sprite_pixel(&pixels), RED);
        let [r, g, b, _] = cube_pixel(&pixels);
        assert!(b > 32 && b > r && b > g, "cube is {:?}", [r, g, b]);
        assert_eq!(pixel(&pixels, 62, 62), [0, 0, 0, 255], "background");
    }

    #[derive(Default)]
    struct GenerationProbe {
        seen: Vec<u64>,
    }

    impl FrameOverlay for GenerationProbe {
        fn draw(&mut self, target: OverlayTarget<'_>) {
            self.seen.push(target.device_generation);
        }
    }

    #[test]
    fn a_lost_device_is_recreated_with_every_resource() {
        let Some(mut context) = context() else {
            return;
        };
        let scene = Scene::new(&mut context);
        let mut probe = GenerationProbe::default();
        scene.render(&mut context, Some(&mut probe));
        let before = context.read_offscreen();

        context.lose_device();
        // The next frame notices the loss and recreates the device instead of drawing.
        scene.render(&mut context, Some(&mut probe));
        assert_eq!(context.device_generation(), 1);
        assert!(context.gpu.lost().is_none());

        scene.render(&mut context, Some(&mut probe));
        assert_eq!(context.read_offscreen(), before);
        assert_eq!(probe.seen, [0, 1], "the overlay sees the new generation");
        assert_eq!(
            context.material(scene.material).unwrap().base_color_texture,
            Some(TextureId(1))
        );
        assert!(context.mesh_bounds(scene.mesh).is_some());
    }

    #[test]
    fn changes_made_while_the_device_is_lost_survive_recovery() {
        let Some(mut context) = context() else {
            return;
        };
        let scene = Scene::new(&mut context);
        context.lose_device();

        // Calls on a lost device are silently ignored by wgpu; the sources still change.
        context
            .update_texture_rgba8(
                scene.sprite,
                Rgba8Image {
                    width: 1,
                    height: 1,
                    pixels: &[0, 255, 0, 255],
                },
                SamplerFilter::Nearest,
                None,
            )
            .unwrap();
        let late = context
            .create_texture_rgba8(1, 1, &[255, 255, 255, 255], SamplerFilter::Nearest, None)
            .unwrap();
        assert_eq!(late, TextureId(2));

        let pixels = scene.pixels(&mut context);
        assert_eq!(context.device_generation(), 1);
        assert_eq!(sprite_pixel(&pixels), [0, 255, 0, 255]);
    }

    #[test]
    fn replaced_shaders_survive_device_loss() {
        let Some(mut context) = context() else {
            return;
        };
        let scene = Scene::new(&mut context);
        let yellow_sprites = SPRITE_SHADER.replace(
            "return tex_color * in.color;",
            "return vec4<f32>(1.0, 1.0, 0.0, 1.0);",
        );
        assert_ne!(yellow_sprites, SPRITE_SHADER);
        let white_meshes = MESH_SHADER.replace(
            "return vec4<f32>(tone_map(color), albedo.a);",
            "return vec4<f32>(1.0, 1.0, 1.0, 1.0);",
        );
        assert_ne!(white_meshes, MESH_SHADER);
        context.reload_sprite_shader(&yellow_sprites).unwrap();
        context.reload_mesh_shader(&white_meshes).unwrap();
        let before = scene.pixels(&mut context);
        assert_eq!(sprite_pixel(&before), [255, 255, 0, 255]);
        assert_eq!(cube_pixel(&before), [255, 255, 255, 255]);

        context.lose_device();
        assert_eq!(scene.pixels(&mut context), before);
    }

    /// Log records, with the thread that wrote them, for checking NFR-5.5's `log::error!`.
    static RECORDS: Mutex<Vec<(ThreadId, log::Level, String)>> = Mutex::new(Vec::new());

    struct Capture;

    impl log::Log for Capture {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }

        fn log(&self, record: &log::Record<'_>) {
            RECORDS.lock().unwrap().push((
                std::thread::current().id(),
                record.level(),
                record.args().to_string(),
            ));
        }

        fn flush(&self) {}
    }

    /// Captures log records from now on and returns a function giving the errors this
    /// thread logged since.
    fn capture_errors() -> impl Fn() -> Vec<String> {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            log::set_logger(&Capture).unwrap();
            log::set_max_level(log::LevelFilter::Trace);
        });
        let thread = std::thread::current().id();
        let start = RECORDS.lock().unwrap().len();
        move || {
            RECORDS.lock().unwrap()[start..]
                .iter()
                .filter(|(id, level, _)| *id == thread && *level == log::Level::Error)
                .map(|(_, _, message)| message.clone())
                .collect()
        }
    }

    /// The 1-based line of `source` that contains `text`.
    fn line_of(source: &str, text: &str) -> usize {
        source.lines().position(|line| line.contains(text)).unwrap() + 1
    }

    #[test]
    fn invalid_shaders_report_line_and_column_and_keep_the_previous_pipeline() {
        let Some(mut context) = context() else {
            return;
        };
        let scene = Scene::new(&mut context);
        let errors = capture_errors();

        let broken = SPRITE_SHADER.replace("tex_color * in.color", "tex_color * in.colour");
        let message = context.reload_sprite_shader(&broken).unwrap_err();
        let line = line_of(&broken, "in.colour");
        assert!(message.contains(&format!("{line}:")), "{message}");
        assert!(message.contains("colour"), "{message}");

        let broken = MESH_SHADER.replace("albedo.a);", "albedo.alpha);");
        let message = context.reload_mesh_shader(&broken).unwrap_err();
        let line = line_of(&broken, "albedo.alpha");
        assert!(message.contains(&format!("{line}:")), "{message}");

        let logged = errors();
        assert_eq!(logged.len(), 2, "{logged:?}");
        assert!(
            logged
                .iter()
                .all(|m| m.starts_with("WGSL shader/pipeline error:"))
        );
        assert!(logged[0].contains("colour") && logged[1].contains("alpha"));

        // The built-in pipelines are still in use.
        let pixels = scene.pixels(&mut context);
        assert_eq!(sprite_pixel(&pixels), RED);
        let [r, _, b, _] = cube_pixel(&pixels);
        assert!(b > r, "the cube is still lit and blue");
    }

    #[test]
    fn shaders_that_do_not_match_the_pipeline_are_errors_not_panics() {
        let Some(mut context) = context() else {
            return;
        };
        let errors = capture_errors();
        // Valid WGSL whose entry point the pipeline does not find.
        let renamed = SPRITE_SHADER.replace("fn fs_main", "fn fragment_main");
        assert!(context.reload_sprite_shader(&renamed).is_err());
        let renamed = MESH_SHADER.replace("fn vs_main", "fn vertex_main");
        assert!(context.reload_mesh_shader(&renamed).is_err());
        assert_eq!(errors().len(), 2);
    }
}
