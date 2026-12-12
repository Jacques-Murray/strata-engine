#![forbid(unsafe_code)]
//! `wgpu` renderer for Strata Engine: surface management, the 2D camera, textures and batched
//! sprites.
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
#[cfg(feature = "assets")]
mod gpu_assets;
mod overlay;
pub mod texture;

pub use batch::{DrawRun, Sprite, SpriteBatcher, UvRect, Vertex2D};
pub use camera::{Camera2D, CameraGpu};
pub use overlay::{FrameOverlay, OverlayTarget};
pub use texture::{Rgba8Image, SamplerFilter, Texture2D, TextureId};
/// The `wgpu` version the renderer uses, for code that draws through [`FrameOverlay`].
pub use wgpu;

/// The built-in sprite shader. A replacement passed to [`RenderContext::reload_sprite_shader`]
/// must keep its entry points (`vs_main`, `fs_main`), vertex inputs and bind groups.
pub const SPRITE_SHADER: &str = include_str!("sprite_2d.wgsl");

/// Registers the reflectable render components ([`Sprite`] as `"Sprite"`).
///
/// # Errors
/// Returns a [`RegistrationError`](strata_ecs::RegistrationError) if the name or type is
/// already registered.
#[cfg(feature = "ecs")]
pub fn register_types(
    registry: &mut strata_ecs::TypeRegistry,
) -> Result<(), strata_ecs::RegistrationError> {
    registry.register::<Sprite>("Sprite")?;
    Ok(())
}

use std::sync::Arc;
use wgpu::util::DeviceExt;
use winit::dpi::PhysicalSize;
use winit::window::Window;

const DEFAULT_MAX_QUADS: usize = 10_000;

/// Encapsulates the `wgpu` instance, device, queue, swapchain, and 2D sprite rendering pipeline.
pub struct RenderContext {
    instance: wgpu::Instance,
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    size: PhysicalSize<u32>,
    camera_gpu: CameraGpu,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    textures: Vec<Texture2D>,
    sprite_pipeline_layout: wgpu::PipelineLayout,
    sprite_pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_format: wgpu::IndexFormat,
    batcher: SpriteBatcher,
    last_draw_calls: u32,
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

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|e| format!("No suitable GPU adapter found: {e}"))?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .map_err(|e| format!("Failed to request device: {e}"))?;

        let width = size.width.max(1);
        let height = size.height.max(1);

        let config = surface
            .get_default_config(&adapter, width, height)
            .ok_or_else(|| "Surface is incompatible with selected GPU adapter".to_string())?;

        let surface_configured =
            size.width > 0 && size.height > 0 && try_configure(&surface, &device, &config);

        let camera_layout = CameraGpu::bind_group_layout(&device);
        let texture_bind_group_layout = Texture2D::bind_group_layout(&device);

        let initial_camera = Camera2D::new(width, height);
        let camera_gpu = CameraGpu::new(&device, &camera_layout, &initial_camera);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Sprite2D Pipeline Layout"),
            bind_group_layouts: &[Some(&camera_layout), Some(&texture_bind_group_layout)],
            immediate_size: 0,
        });

        let sprite_pipeline =
            Self::compile_sprite_pipeline(&device, &pipeline_layout, config.format, SPRITE_SHADER)?;

        let batcher = SpriteBatcher::new(DEFAULT_MAX_QUADS);
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Sprite2D Dynamic Vertex Buffer"),
            size: (DEFAULT_MAX_QUADS * 4 * std::mem::size_of::<Vertex2D>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let (index_buffer, index_format) = Self::create_static_index_buffer(&device, &batcher);

        Ok(Self {
            instance,
            window,
            surface,
            device,
            queue,
            config,
            size,
            camera_gpu,
            texture_bind_group_layout,
            textures: Vec::new(),
            sprite_pipeline_layout: pipeline_layout,
            sprite_pipeline,
            vertex_buffer,
            index_buffer,
            index_format,
            batcher,
            last_draw_calls: 0,
            surface_configured,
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
        let id = self.next_texture_id()?;
        let tex = Texture2D::from_rgba8(
            &self.device,
            &self.queue,
            &self.texture_bind_group_layout,
            id,
            Rgba8Image {
                width,
                height,
                pixels: rgba,
            },
            filter,
            label,
        )?;
        self.textures.push(tex);
        Ok(id)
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
        let id = self.next_texture_id()?;
        let tex = Texture2D::from_encoded_bytes(
            &self.device,
            &self.queue,
            &self.texture_bind_group_layout,
            id,
            bytes,
            filter,
            label,
        )?;
        self.textures.push(tex);
        Ok(id)
    }

    /// Replaces the pixels (and size) of an existing texture, keeping its [`TextureId`], so
    /// sprites that use it show the new image from the next frame on.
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
        if index >= self.textures.len() {
            return Err(format!("Unknown texture {id:?}"));
        }
        let tex = Texture2D::from_rgba8(
            &self.device,
            &self.queue,
            &self.texture_bind_group_layout,
            id,
            image,
            filter,
            label,
        )?;
        self.textures[index] = tex;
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
            &self.device,
            &self.sprite_pipeline_layout,
            self.config.format,
            wgsl,
        )?;
        self.sprite_pipeline = pipeline;
        Ok(())
    }

    /// The GPU device, for code that renders through a [`FrameOverlay`].
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The GPU queue, for code that renders through a [`FrameOverlay`].
    #[must_use]
    pub const fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// The colour format of the window surface.
    #[must_use]
    pub const fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    fn next_texture_id(&self) -> Result<TextureId, String> {
        u32::try_from(self.textures.len())
            .map(TextureId)
            .map_err(|_| "Texture limit exceeded".to_string())
    }

    /// Returns the number of GPU `draw_indexed` calls issued during the previous frame.
    #[must_use]
    pub const fn last_draw_calls(&self) -> u32 {
        self.last_draw_calls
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
        }
    }

    /// (Re)configures the surface for the current size, recording whether it succeeded.
    fn reconfigure_surface(&mut self) {
        self.surface_configured = self.size.width > 0
            && self.size.height > 0
            && try_configure(&self.surface, &self.device, &self.config);
    }

    fn recreate_surface(&mut self) -> Result<(), String> {
        self.surface = self
            .instance
            .create_surface(Arc::clone(&self.window))
            .map_err(|e| format!("Failed to recreate lost surface: {e}"))?;

        if self.size.width > 0 && self.size.height > 0 {
            self.reconfigure_surface();
        }
        Ok(())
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
        mut draw_fn: F,
        overlay: Option<&mut dyn FrameOverlay>,
    ) -> Result<(), String>
    where
        F: FnMut(&mut SpriteBatcher),
    {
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

        let (output, is_suboptimal) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => (texture, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => (texture, true),
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.reconfigure_surface();
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                log::warn!("Swapchain surface lost; recreating surface...");
                self.recreate_surface()?;
                return Ok(());
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                log::error!("Surface texture acquisition raised a wgpu validation error");
                return Ok(());
            }
        };

        self.camera_gpu.update(&self.queue, camera);

        self.batcher.begin();
        draw_fn(&mut self.batcher);
        let (vertices, runs) = self.batcher.prepare();

        if !vertices.is_empty() {
            self.queue
                .write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(vertices));
        }

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Frame Encoder"),
            });

        let mut draw_calls = 0;

        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Main 2D Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if !runs.is_empty() {
                render_pass.set_pipeline(&self.sprite_pipeline);
                render_pass.set_bind_group(0, self.camera_gpu.bind_group(), &[]);
                render_pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
                render_pass.set_index_buffer(self.index_buffer.slice(..), self.index_format);

                for run in runs {
                    if let Some(tex) = self.textures.get(run.texture.0 as usize) {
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

        self.last_draw_calls = draw_calls;
        if let Some(overlay) = overlay {
            overlay.draw(OverlayTarget {
                device: &self.device,
                queue: &self.queue,
                encoder: &mut encoder,
                view: &view,
                size: [self.size.width, self.size.height],
                format: self.config.format,
            });
        }
        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(output);

        if is_suboptimal {
            self.reconfigure_surface();
        }

        Ok(())
    }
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
