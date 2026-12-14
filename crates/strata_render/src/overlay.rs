//! Drawing on top of the scene (the editor overlay, debug views).

/// Everything an overlay needs to record its own render pass over the finished scene.
pub struct OverlayTarget<'a> {
    /// The GPU device.
    pub device: &'a wgpu::Device,
    /// The GPU queue, for buffer and texture uploads before the pass.
    pub queue: &'a wgpu::Queue,
    /// The frame's command encoder. The scene pass has ended; the frame is submitted after
    /// the overlay returns.
    pub encoder: &'a mut wgpu::CommandEncoder,
    /// The surface texture holding the rendered scene. Load it (`LoadOp::Load`) to draw on
    /// top.
    pub view: &'a wgpu::TextureView,
    /// Surface size in physical pixels.
    pub size: [u32; 2],
    /// Surface colour format.
    pub format: wgpu::TextureFormat,
    /// How many times the GPU device has been recreated after being lost (NFR-5.4). When it
    /// changes, every resource the overlay made on an earlier device is gone and must be
    /// created again on `device`.
    pub device_generation: u64,
}

/// Something drawn after the sprites, in a render pass of its own (SRS §3.1.2: the editor
/// overlay is rendered atop the scene framebuffer).
pub trait FrameOverlay {
    /// Records the overlay's commands into `target.encoder`.
    fn draw(&mut self, target: OverlayTarget<'_>);
}
