//! A small `egui` renderer on the engine's `wgpu` (SRS §1.4.1: `egui-wgpu` targets an older
//! `wgpu`). It draws tessellated meshes with per-mesh scissor rectangles and keeps egui's
//! managed textures (the font atlas and any images) on the GPU.

use egui::epaint::textures::{TextureFilter, TextureWrapMode};
use egui::epaint::{ClippedPrimitive, ImageData, ImageDelta, Primitive};
use egui::{ColorImage, TextureId, TextureOptions, TexturesDelta};
use std::collections::HashMap;
use std::sync::Arc;
use strata_render::OverlayTarget;
use strata_render::wgpu;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Locals {
    screen_size: [f32; 2],
    padding: [f32; 2],
}

struct GpuTexture {
    texture: wgpu::Texture,
    options: TextureOptions,
    bind_group: wgpu::BindGroup,
}

/// Grow-only GPU buffer.
struct DynamicBuffer {
    buffer: wgpu::Buffer,
    capacity: u64,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

impl DynamicBuffer {
    fn new(device: &wgpu::Device, usage: wgpu::BufferUsages, label: &'static str) -> Self {
        let capacity = 64 * 1024;
        Self {
            buffer: create_buffer(device, capacity, usage, label),
            capacity,
            usage,
            label,
        }
    }

    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) {
        let needed = bytes.len() as u64;
        if needed > self.capacity {
            self.capacity = needed.next_power_of_two();
            self.buffer = create_buffer(device, self.capacity, self.usage, self.label);
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytes);
        }
    }
}

fn create_buffer(
    device: &wgpu::Device,
    size: u64,
    usage: wgpu::BufferUsages,
    label: &'static str,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// One mesh's slice of the shared vertex and index buffers.
struct DrawCommand {
    scissor: [u32; 4],
    texture: TextureId,
    indices: std::ops::Range<u32>,
    base_vertex: i32,
}

pub struct EguiRenderer {
    pipeline: wgpu::RenderPipeline,
    locals: wgpu::Buffer,
    locals_bind_group: wgpu::BindGroup,
    texture_layout: wgpu::BindGroupLayout,
    samplers: HashMap<TextureOptions, wgpu::Sampler>,
    textures: HashMap<TextureId, GpuTexture>,
    vertices: DynamicBuffer,
    indices: DynamicBuffer,
    /// What the next [`EguiRenderer::draw`] paints.
    primitives: Vec<ClippedPrimitive>,
    pixels_per_point: f32,
    /// Texture changes not yet applied; kept across frames in which nothing is drawn.
    textures_delta: TexturesDelta,
    /// Scratch space reused every frame.
    vertex_bytes: Vec<u8>,
    index_data: Vec<u32>,
    commands: Vec<DrawCommand>,
    /// The device generation the GPU objects were made on, once drawn (NFR-5.4).
    generation: Option<u64>,
    /// A copy of every managed texture as egui last set it, to upload again to a new device:
    /// egui sends each texture once, then only changes.
    images: HashMap<TextureId, (Arc<ColorImage>, TextureOptions)>,
}

impl EguiRenderer {
    #[allow(clippy::too_many_lines)] // Pipeline descriptors.
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("egui shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("egui.wgsl").into()),
        });

        let locals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("egui locals layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("egui texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let locals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("egui locals"),
            contents: bytemuck::bytes_of(&Locals {
                screen_size: [1.0, 1.0],
                padding: [0.0; 2],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let locals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("egui locals"),
            layout: &locals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: locals.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("egui pipeline layout"),
            bind_group_layouts: &[Some(&locals_layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        // An sRGB surface encodes on write, so the shader must output linear values.
        let fragment_entry = if format.remove_srgb_suffix() == format {
            "fs_main_gamma"
        } else {
            "fs_main_linear"
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("egui pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<egui::epaint::Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2,
                        1 => Float32x2,
                        2 => Uint32,
                    ],
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment_entry),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    // egui colours are premultiplied.
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                // egui does not keep a consistent winding order.
                cull_mode: None,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            pipeline,
            locals,
            locals_bind_group,
            texture_layout,
            samplers: HashMap::new(),
            textures: HashMap::new(),
            vertices: DynamicBuffer::new(device, wgpu::BufferUsages::VERTEX, "egui vertices"),
            indices: DynamicBuffer::new(device, wgpu::BufferUsages::INDEX, "egui indices"),
            primitives: Vec::new(),
            pixels_per_point: 1.0,
            textures_delta: TexturesDelta::default(),
            vertex_bytes: Vec::new(),
            index_data: Vec::new(),
            commands: Vec::new(),
            generation: None,
            images: HashMap::new(),
        }
    }

    /// Recreates every GPU object on `device`, after the old device was lost, and uploads
    /// the managed textures again.
    fn recreate(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) {
        let mut fresh = Self::new(device, format);
        // `EguiRenderer` implements `Drop`, so its fields are swapped rather than moved out.
        std::mem::swap(&mut self.pipeline, &mut fresh.pipeline);
        std::mem::swap(&mut self.locals, &mut fresh.locals);
        std::mem::swap(&mut self.locals_bind_group, &mut fresh.locals_bind_group);
        std::mem::swap(&mut self.texture_layout, &mut fresh.texture_layout);
        std::mem::swap(&mut self.samplers, &mut fresh.samplers);
        std::mem::swap(&mut self.vertices, &mut fresh.vertices);
        std::mem::swap(&mut self.indices, &mut fresh.indices);
        self.textures.clear();
        for (id, (image, options)) in std::mem::take(&mut self.images) {
            self.update_texture(device, queue, id, &ImageDelta::full(image, options));
        }
    }

    /// Sets what the next [`EguiRenderer::draw`] paints. Texture changes accumulate until
    /// they are applied, so none is lost when a frame is skipped.
    pub fn set_frame(
        &mut self,
        primitives: Vec<ClippedPrimitive>,
        textures_delta: TexturesDelta,
        pixels_per_point: f32,
    ) {
        self.primitives = primitives;
        self.textures_delta.append(textures_delta);
        self.pixels_per_point = pixels_per_point;
    }

    /// Paints nothing from now on (the overlay was closed).
    pub fn clear_frame(&mut self) {
        self.primitives.clear();
    }

    /// Whether drawing would do anything.
    pub fn has_work(&self) -> bool {
        !self.primitives.is_empty() || !self.textures_delta.is_empty()
    }

    pub fn draw(&mut self, target: OverlayTarget<'_>) {
        let OverlayTarget {
            device,
            queue,
            encoder,
            view,
            size,
            format,
            device_generation,
        } = target;

        if self
            .generation
            .is_some_and(|generation| generation != device_generation)
        {
            self.recreate(device, queue, format);
        }
        self.generation = Some(device_generation);

        let mut delta = std::mem::take(&mut self.textures_delta);
        for (id, patches) in &delta.set {
            for patch in patches {
                self.update_texture(device, queue, *id, patch);
            }
        }

        self.build_commands(size);
        self.vertices.write(device, queue, &self.vertex_bytes);
        self.indices
            .write(device, queue, bytemuck::cast_slice(&self.index_data));

        #[allow(clippy::cast_precision_loss)] // Screen sizes are far below 2^24.
        let screen_size = [
            size[0] as f32 / self.pixels_per_point,
            size[1] as f32 / self.pixels_per_point,
        ];
        queue.write_buffer(
            &self.locals,
            0,
            bytemuck::bytes_of(&Locals {
                screen_size,
                padding: [0.0; 2],
            }),
        );

        if !self.commands.is_empty() {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Editor Overlay Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.locals_bind_group, &[]);
            pass.set_vertex_buffer(0, self.vertices.buffer.slice(..));
            pass.set_index_buffer(self.indices.buffer.slice(..), wgpu::IndexFormat::Uint32);
            for command in &self.commands {
                let Some(texture) = self.textures.get(&command.texture) else {
                    continue;
                };
                let [x, y, width, height] = command.scissor;
                pass.set_scissor_rect(x, y, width, height);
                pass.set_bind_group(1, &texture.bind_group, &[]);
                pass.draw_indexed(command.indices.clone(), command.base_vertex, 0..1);
            }
        }

        for id in &delta.free {
            self.textures.remove(id);
            self.images.remove(id);
        }
        // Applied; egui asserts that no delta is dropped unhandled.
        delta.clear();
    }

    /// Packs every mesh into the scratch vertex and index data and records one draw per mesh.
    fn build_commands(&mut self, size: [u32; 2]) {
        self.vertex_bytes.clear();
        self.index_data.clear();
        self.commands.clear();
        let mut vertex_count: usize = 0;
        for primitive in &self.primitives {
            let Primitive::Mesh(mesh) = &primitive.primitive else {
                // Paint callbacks are for custom GPU code; the editor uses none.
                continue;
            };
            if mesh.indices.is_empty() {
                continue;
            }
            let Some(scissor) = scissor_rect(primitive.clip_rect, self.pixels_per_point, size)
            else {
                continue;
            };
            let (Ok(first), Ok(base_vertex)) = (
                u32::try_from(self.index_data.len()),
                i32::try_from(vertex_count),
            ) else {
                break;
            };
            self.vertex_bytes
                .extend_from_slice(bytemuck::cast_slice(&mesh.vertices));
            self.index_data.extend_from_slice(&mesh.indices);
            let Ok(count) = u32::try_from(mesh.indices.len()) else {
                break;
            };
            self.commands.push(DrawCommand {
                scissor,
                texture: mesh.texture_id,
                indices: first..first + count,
                base_vertex,
            });
            vertex_count += mesh.vertices.len();
        }
    }

    fn update_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: TextureId,
        delta: &egui::epaint::ImageDelta,
    ) {
        let ImageData::Color(image) = &delta.image;
        let (Ok(width), Ok(height)) = (u32::try_from(image.width()), u32::try_from(image.height()))
        else {
            return;
        };
        if width == 0 || height == 0 {
            return;
        }
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let origin = if let Some([x, y]) = delta.pos {
            // A patch of an existing texture.
            let Some(existing) = self.textures.get_mut(&id) else {
                log::warn!("egui patched texture {id:?} before creating it");
                return;
            };
            if existing.options != delta.options {
                existing.bind_group = create_bind_group(
                    device,
                    &self.texture_layout,
                    &mut self.samplers,
                    &existing.texture,
                    delta.options,
                );
                existing.options = delta.options;
            }
            if let Some((copy, options)) = self.images.get_mut(&id) {
                patch_image(Arc::make_mut(copy), [x, y], image);
                *options = delta.options;
            }
            let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
                return;
            };
            wgpu::Origin3d { x, y, z: 0 }
        } else {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("egui texture"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // Gamma-encoded data that the shader blends as-is, so not an sRGB format.
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let bind_group = create_bind_group(
                device,
                &self.texture_layout,
                &mut self.samplers,
                &texture,
                delta.options,
            );
            self.textures.insert(
                id,
                GpuTexture {
                    texture,
                    options: delta.options,
                    bind_group,
                },
            );
            self.images.insert(id, (Arc::clone(image), delta.options));
            wgpu::Origin3d::ZERO
        };

        let Some(gpu) = self.textures.get(&id) else {
            return;
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &gpu.texture,
                mip_level: 0,
                origin,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(image.pixels()),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            size,
        );
    }
}

impl Drop for EguiRenderer {
    fn drop(&mut self) {
        // Pending changes die with the GPU textures they were meant for.
        self.textures_delta.clear();
    }
}

/// Copies `patch` into `image` with its top-left corner at `[x, y]`, clipped to `image`.
fn patch_image(image: &mut ColorImage, [x, y]: [usize; 2], patch: &ColorImage) {
    let width = image.width();
    let columns = patch.width().min(width.saturating_sub(x));
    if columns == 0 {
        return;
    }
    for (row, source) in patch.pixels().chunks_exact(patch.width()).enumerate() {
        let start = (y + row) * width + x;
        let Some(target) = image.pixels_mut().get_mut(start..start + columns) else {
            break;
        };
        target.copy_from_slice(&source[..columns]);
    }
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    samplers: &mut HashMap<TextureOptions, wgpu::Sampler>,
    texture: &wgpu::Texture,
    options: TextureOptions,
) -> wgpu::BindGroup {
    let sampler = samplers
        .entry(options)
        .or_insert_with(|| create_sampler(device, options));
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("egui texture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn create_sampler(device: &wgpu::Device, options: TextureOptions) -> wgpu::Sampler {
    let filter = |f: TextureFilter| match f {
        TextureFilter::Nearest => wgpu::FilterMode::Nearest,
        TextureFilter::Linear => wgpu::FilterMode::Linear,
    };
    let address = match options.wrap_mode {
        TextureWrapMode::ClampToEdge => wgpu::AddressMode::ClampToEdge,
        TextureWrapMode::Repeat => wgpu::AddressMode::Repeat,
        TextureWrapMode::MirroredRepeat => wgpu::AddressMode::MirrorRepeat,
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("egui sampler"),
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: filter(options.magnification),
        min_filter: filter(options.minification),
        ..Default::default()
    })
}

/// Converts a clip rectangle in points to a scissor rectangle `[x, y, width, height]` in
/// pixels, clamped to the surface. `None` if nothing of it is visible.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // Clamped to the surface, which is far below 2^24 pixels.
fn scissor_rect(clip: egui::Rect, pixels_per_point: f32, size: [u32; 2]) -> Option<[u32; 4]> {
    let clamp = |v: f32, max: u32| (v * pixels_per_point).round().clamp(0.0, max as f32) as u32;
    let min_x = clamp(clip.min.x, size[0]);
    let min_y = clamp(clip.min.y, size[1]);
    let max_x = clamp(clip.max.x, size[0]);
    let max_y = clamp(clip.max.y, size[1]);
    (max_x > min_x && max_y > min_y).then(|| [min_x, min_y, max_x - min_x, max_y - min_y])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scissor_rects_are_clamped_to_the_surface() {
        let rect = egui::Rect::from_min_max(egui::pos2(-10.0, 5.0), egui::pos2(50.0, 500.0));
        assert_eq!(scissor_rect(rect, 2.0, [80, 200]), Some([0, 10, 80, 190]));
        let outside = egui::Rect::from_min_max(egui::pos2(100.0, 0.0), egui::pos2(120.0, 10.0));
        assert_eq!(scissor_rect(outside, 1.0, [80, 200]), None);
    }

    #[test]
    fn patches_are_copied_into_the_image_and_clipped() {
        let red = egui::Color32::RED;
        let blue = egui::Color32::BLUE;
        let mut image = ColorImage::filled([4, 3], red);
        patch_image(&mut image, [1, 1], &ColorImage::filled([2, 1], blue));
        // Hangs off the right edge: only the column inside is copied.
        patch_image(&mut image, [3, 2], &ColorImage::filled([2, 1], blue));
        // Entirely outside: ignored.
        patch_image(&mut image, [9, 0], &ColorImage::filled([1, 1], blue));
        let expected = [
            [red, red, red, red],
            [red, blue, blue, red],
            [red, red, red, blue],
        ];
        assert_eq!(image.pixels(), expected.as_flattened());
    }

    fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .ok()?;
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
    }

    fn draw(
        renderer: &mut EguiRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        generation: u64,
    ) {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 16,
                height: 16,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        renderer.draw(OverlayTarget {
            device,
            queue,
            encoder: &mut encoder,
            view: &view,
            size: [16, 16],
            format,
            device_generation: generation,
        });
        queue.submit([encoder.finish()]);
    }

    /// One triangle showing `texture`.
    fn triangle(texture: TextureId) -> Vec<ClippedPrimitive> {
        let mut mesh = egui::Mesh::with_texture(texture);
        let uv = egui::pos2(0.0, 0.0);
        for pos in [
            egui::pos2(0.0, 0.0),
            egui::pos2(16.0, 0.0),
            egui::pos2(0.0, 16.0),
        ] {
            mesh.vertices.push(egui::epaint::Vertex {
                pos,
                uv,
                color: egui::Color32::WHITE,
            });
        }
        mesh.indices = vec![0, 1, 2];
        vec![ClippedPrimitive {
            clip_rect: egui::Rect::EVERYTHING,
            primitive: Primitive::Mesh(mesh),
        }]
    }

    /// NFR-5.4: on a new device generation the renderer uploads egui's textures again,
    /// patches included, although egui never resends them.
    #[test]
    fn textures_are_uploaded_again_to_a_new_device() {
        let Some((device, queue)) = gpu() else {
            eprintln!("No GPU adapter; skipping");
            return;
        };
        let font = TextureId::Managed(0);
        let options = TextureOptions::LINEAR;
        let mut delta = TexturesDelta::default();
        delta.set.insert(
            font,
            [ImageDelta::full(
                ColorImage::filled([4, 4], egui::Color32::RED),
                options,
            )]
            .into(),
        );
        let mut renderer = EguiRenderer::new(&device, wgpu::TextureFormat::Rgba8Unorm);
        renderer.set_frame(Vec::new(), delta, 1.0);
        draw(&mut renderer, &device, &queue, 0);

        let mut patch = TexturesDelta::default();
        patch.set.insert(
            font,
            [ImageDelta::partial(
                [0, 0],
                ColorImage::filled([1, 1], egui::Color32::BLUE),
                options,
            )]
            .into(),
        );
        renderer.set_frame(Vec::new(), patch, 1.0);
        draw(&mut renderer, &device, &queue, 0);

        let Some((new_device, new_queue)) = gpu() else {
            return;
        };
        device.destroy();
        // Drawing with objects from the old device would be a validation error (a panic).
        renderer.set_frame(triangle(font), TexturesDelta::default(), 1.0);
        draw(&mut renderer, &new_device, &new_queue, 1);
        assert_eq!(renderer.commands.len(), 1);

        assert!(renderer.textures.contains_key(&font));
        let (image, _) = &renderer.images[&font];
        assert_eq!(image.pixels()[0], egui::Color32::BLUE);
        assert_eq!(image.pixels()[1], egui::Color32::RED);
        assert_eq!(renderer.generation, Some(1));
    }
}
