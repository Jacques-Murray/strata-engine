//! Textures and the sprite shader loaded through `strata_assets`, re-uploaded to the GPU when
//! the asset server reloads their files (FR-5.2).

use crate::{RenderContext, Rgba8Image, SamplerFilter, TextureId};
use std::path::Path;
use strata_assets::{AssetServer, Handle, Image, Text};

/// Shown until a loaded texture's file has been decoded: one opaque white pixel, so tinted
/// sprites keep their colour.
const PLACEHOLDER: [u8; 4] = [255, 255, 255, 255];

struct TrackedTexture {
    handle: Handle<Image>,
    id: TextureId,
    filter: SamplerFilter,
    /// The handle version on the GPU; 0 means the placeholder.
    version: u32,
}

#[derive(Default)]
pub(crate) struct GpuAssets {
    textures: Vec<TrackedTexture>,
    shader: Option<(Handle<Text>, u32)>,
}

impl RenderContext {
    /// Loads a PNG or JPEG through `server` and returns its texture id at once. Until the file
    /// is decoded the texture is a single white pixel; whenever the server (re)loads the file,
    /// the new pixels are uploaded under the same id, so a hot-reloaded image appears without
    /// touching the sprites that use it. A file that fails to load keeps the last good image.
    ///
    /// # Errors
    /// Returns an error string if the path is not inside the asset root or the texture limit
    /// is reached.
    pub fn load_texture(
        &mut self,
        server: &AssetServer,
        path: impl AsRef<Path>,
        filter: SamplerFilter,
    ) -> Result<TextureId, String> {
        let handle = server
            .load::<Image>(path.as_ref())
            .map_err(|e| e.to_string())?;
        let label = handle.path().display().to_string();
        let id = self.create_texture_rgba8(1, 1, &PLACEHOLDER, filter, Some(&label))?;
        self.gpu_assets.textures.push(TrackedTexture {
            handle,
            id,
            filter,
            version: 0,
        });
        Ok(id)
    }

    /// Uses the WGSL file at `path` as the sprite shader, compiling it once loaded and again
    /// whenever it changes. The shader must keep the interface of
    /// [`SPRITE_SHADER`](crate::SPRITE_SHADER); one that fails to compile is reported with
    /// its line and column and the previous pipeline stays in use (NFR-5.5).
    ///
    /// # Errors
    /// Returns an error string if the path is not inside the asset root.
    pub fn load_sprite_shader(
        &mut self,
        server: &AssetServer,
        path: impl AsRef<Path>,
    ) -> Result<(), String> {
        let handle = server
            .load::<Text>(path.as_ref())
            .map_err(|e| e.to_string())?;
        self.gpu_assets.shader = Some((handle, 0));
        Ok(())
    }

    /// Uploads every tracked asset whose handle has a newer version than the GPU copy. Does
    /// not allocate when nothing changed (NFR-5.3).
    pub(crate) fn sync_assets(&mut self) {
        let mut textures = std::mem::take(&mut self.gpu_assets.textures);
        for texture in &mut textures {
            let version = texture.handle.version();
            if version == texture.version {
                continue;
            }
            texture.version = version;
            let Some(image) = texture.handle.get() else {
                continue;
            };
            let label = texture.handle.path().display().to_string();
            let result = self.update_texture_rgba8(
                texture.id,
                Rgba8Image {
                    width: image.width,
                    height: image.height,
                    pixels: &image.pixels,
                },
                texture.filter,
                Some(&label),
            );
            match result {
                Ok(()) => log::info!("Uploaded texture {label}"),
                Err(e) => log::error!("Texture {label} could not be uploaded: {e}"),
            }
        }
        self.gpu_assets.textures = textures;

        let Some((handle, uploaded)) = self.gpu_assets.shader.as_mut() else {
            return;
        };
        let version = handle.version();
        if version == *uploaded {
            return;
        }
        *uploaded = version;
        let Some(source) = handle.get() else {
            return;
        };
        let path = handle.path().display().to_string();
        match self.reload_sprite_shader(&source.0) {
            Ok(()) => log::info!("Compiled sprite shader {path}"),
            Err(_) => log::warn!("Sprite shader {path} has errors; keeping the previous one"),
        }
    }
}
