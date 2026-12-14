/// Opaque handle identifying a GPU texture registered with [`RenderContext`](crate::RenderContext).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct TextureId(pub u32);

/// Texture filtering mode used during sampling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplerFilter {
    /// Crisp nearest-neighbor sampling ideal for pixel art.
    Nearest,
    /// Smooth bilinear filtering.
    Linear,
}

/// How a texture's RGB values are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColorSpace {
    /// sRGB-encoded colour (`Rgba8UnormSrgb`), decoded to linear when sampled: pictures,
    /// sprites, base colour and emissive maps.
    #[default]
    Srgb,
    /// Linear data (`Rgba8Unorm`), sampled as stored: normal, metallic-roughness and
    /// occlusion maps.
    Linear,
}

impl ColorSpace {
    /// The RGBA8 texture format for this colour space.
    #[must_use]
    pub const fn rgba8_format(self) -> wgpu::TextureFormat {
        match self {
            Self::Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
            Self::Linear => wgpu::TextureFormat::Rgba8Unorm,
        }
    }
}

/// Borrowed, tightly packed RGBA8 pixel data (`width * height * 4` bytes, row-major).
#[derive(Debug, Clone, Copy)]
pub struct Rgba8Image<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
}

impl Rgba8Image<'_> {
    /// Checks dimensions and buffer length so invalid data is reported as an error instead
    /// of triggering a `wgpu` validation panic.
    fn validate(&self, max_dimension: u32) -> Result<(), String> {
        if self.width == 0 || self.height == 0 {
            return Err(format!(
                "Texture dimensions must be non-zero (got {}x{})",
                self.width, self.height
            ));
        }
        if self.width > max_dimension || self.height > max_dimension {
            return Err(format!(
                "Texture {}x{} exceeds the device limit of {max_dimension}px per side",
                self.width, self.height
            ));
        }
        let expected = u64::from(self.width) * u64::from(self.height) * 4;
        if self.pixels.len() as u64 != expected {
            return Err(format!(
                "RGBA8 data for a {}x{} texture must be {expected} bytes (got {})",
                self.width,
                self.height,
                self.pixels.len()
            ));
        }
        Ok(())
    }
}

/// GPU texture, view, sampler, and `@group(1)` bind group.
pub struct Texture2D {
    pub id: TextureId,
    pub width: u32,
    pub height: u32,
    pub bind_group: wgpu::BindGroup,
    /// The view, which 3D materials bind with their own repeating sampler.
    pub(crate) view: wgpu::TextureView,
    /// The filter the texture was created with.
    pub(crate) filter: SamplerFilter,
    /// How its colour is stored.
    pub(crate) color_space: ColorSpace,
}

impl Texture2D {
    /// Creates the bind group layout for `@group(1)` diffuse texture + sampler.
    #[must_use]
    pub fn bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
        device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Texture2D Bind Group Layout"),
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
        })
    }

    /// Uploads raw sRGB RGBA8 pixel bytes to a new GPU texture.
    ///
    /// # Errors
    /// Returns an error string if the image is empty, exceeds the device's maximum 2D texture
    /// dimension, or `pixels` is not exactly `width * height * 4` bytes.
    pub fn from_rgba8(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        id: TextureId,
        image: Rgba8Image<'_>,
        filter: SamplerFilter,
        label: Option<&str>,
    ) -> Result<Self, String> {
        Self::from_rgba8_in(
            device,
            queue,
            layout,
            id,
            image,
            filter,
            ColorSpace::Srgb,
            label,
        )
    }

    /// Uploads raw RGBA8 pixel bytes stored in `color_space` to a new GPU texture.
    ///
    /// # Errors
    /// As [`Texture2D::from_rgba8`].
    #[allow(clippy::too_many_arguments)] // The GPU handles plus what describes the texture.
    pub fn from_rgba8_in(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        id: TextureId,
        image: Rgba8Image<'_>,
        filter: SamplerFilter,
        color_space: ColorSpace,
        label: Option<&str>,
    ) -> Result<Self, String> {
        let Rgba8Image {
            width,
            height,
            pixels: rgba,
        } = image;
        image.validate(device.limits().max_texture_dimension_2d)?;

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: color_space.rgba8_format(),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            size,
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let wgpu_filter = match filter {
            SamplerFilter::Nearest => wgpu::FilterMode::Nearest,
            SamplerFilter::Linear => wgpu::FilterMode::Linear,
        };

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Texture2D Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu_filter,
            min_filter: wgpu_filter,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Texture2D Bind Group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Ok(Self {
            id,
            width,
            height,
            bind_group,
            view,
            filter,
            color_space,
        })
    }

    /// Decodes encoded image bytes (PNG/JPEG) and creates a GPU texture.
    ///
    /// # Errors
    /// Returns an error string if image decoding fails or the decoded image is invalid
    /// (see [`Texture2D::from_rgba8`]).
    pub fn from_encoded_bytes(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        id: TextureId,
        bytes: &[u8],
        filter: SamplerFilter,
        label: Option<&str>,
    ) -> Result<Self, String> {
        let img = decode_rgba8(bytes)?;
        let (width, height) = img.dimensions();
        Self::from_rgba8(
            device,
            queue,
            layout,
            id,
            Rgba8Image {
                width,
                height,
                pixels: &img,
            },
            filter,
            label,
        )
    }
}

/// Decodes PNG or JPEG bytes to RGBA8.
pub(crate) fn decode_rgba8(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    image::load_from_memory(bytes)
        .map(|image| image.to_rgba8())
        .map_err(|e| format!("Failed to decode image bytes: {e}"))
}

/// Reads an RGBA8 texture back from the GPU, row by row without padding. Its width times 4
/// must be a multiple of 256 bytes.
#[cfg(test)]
pub(crate) fn read_rgba8(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Vec<u8> {
    let (width, height) = (texture.width(), texture.height());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Readback"),
        size: u64::from(width * height * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    readback
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    readback.slice(..).get_mapped_range().unwrap().to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba8_image_validation() {
        let pixels = [0u8; 16];
        let ok = Rgba8Image {
            width: 2,
            height: 2,
            pixels: &pixels,
        };
        assert!(ok.validate(8192).is_ok());

        let short = Rgba8Image {
            width: 3,
            height: 2,
            pixels: &pixels,
        };
        assert!(short.validate(8192).is_err());

        let empty = Rgba8Image {
            width: 0,
            height: 2,
            pixels: &[],
        };
        assert!(empty.validate(8192).is_err());

        let too_big = Rgba8Image {
            width: 2,
            height: 2,
            pixels: &pixels,
        };
        assert!(too_big.validate(1).is_err());
    }
}
