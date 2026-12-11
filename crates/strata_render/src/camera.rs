use bytemuck::{Pod, Zeroable};
use strata_core::math::{Mat4, Vec2, Vec3};
use wgpu::util::DeviceExt;

/// Converts a viewport dimension to `f32`, clamping zero (minimized window) to `1`.
#[allow(clippy::cast_precision_loss)] // Exact for all dimensions below 2^24 px.
fn dim_to_f32(dim: u32) -> f32 {
    dim.max(1) as f32
}

/// GPU uniform layout for [`Camera2D`]
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
}

/// Right-handed orthographic 2D camera aligned with `wgpu`'s `0..1` clip-space depth.
#[derive(Debug, Clone)]
pub struct Camera2D {
    pub position: Vec2,
    pub zoom: f32,
    pub rotation: f32,
    viewport_width: f32,
    viewport_height: f32,
}

impl Camera2D {
    /// Creates a new orthographic camera centered at `(0, 0)` with `1.0` zoom.
    #[must_use]
    pub fn new(viewport_width: u32, viewport_height: u32) -> Self {
        Self {
            position: Vec2::ZERO,
            zoom: 1.0,
            rotation: 0.0,
            viewport_width: dim_to_f32(viewport_width),
            viewport_height: dim_to_f32(viewport_height),
        }
    }

    /// Updates the camera viewport dimensions when the window resizes.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.viewport_width = dim_to_f32(width);
        self.viewport_height = dim_to_f32(height);
    }

    /// Computes the combined View-Projection matrix (`0..1` dpeth range).
    #[must_use]
    pub fn view_projection_matrix(&self) -> Mat4 {
        let safe_zoom = self.zoom.max(0.001);
        let half_w = (self.viewport_width * 0.5) / safe_zoom;
        let half_h = (self.viewport_height * 0.5) / safe_zoom;

        // wgpu clip space: Z in [0, 1], Y up (the `directx` convention).
        let proj = glam::camera::rh::proj::directx::orthographic(
            -half_w, half_w, -half_h, half_h, -1000.0, 1000.0,
        );

        let translation =
            Mat4::from_translation(Vec3::new(-self.position.x, -self.position.y, 0.0));
        let rotation = Mat4::from_rotation_z(-self.rotation);
        let view = rotation * translation;

        proj * view
    }

    /// Converts the camera matrix into a GPU-ready [`CameraUniform`].
    #[must_use]
    pub fn to_uniform(&self) -> CameraUniform {
        CameraUniform {
            view_proj: self.view_projection_matrix().to_cols_array_2d(),
        }
    }
}

/// Manages the GPU uniform buffer and `@group(0)` bind group for [`Camera2D`].
pub struct CameraGpu {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl CameraGpu {
    /// Creates the bind group layout `@group(0)` camera uniforms.
    #[must_use]
    pub fn bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Camera2D Bind Group Layout"),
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
        })
    }

    /// Allocates the uniform buffer and bind group from an initial [`Camera2D`].
    #[must_use]
    pub fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, camera: &Camera2D) -> Self {
        let uniform = camera.to_uniform();
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Camera2D Uniform Buffer"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Camera2D Bind Group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });

        Self { buffer, bind_group }
    }

    /// Uploads updated camera matrices to the GPU queue.
    pub fn update(&self, queue: &wgpu::Queue, camera: &Camera2D) {
        let uniform = camera.to_uniform();
        queue.write_buffer(&self.buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// Returns the `@group(0)` bind group.
    #[must_use]
    pub const fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }
}
