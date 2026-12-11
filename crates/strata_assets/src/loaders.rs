//! Built-in asset types and their loaders.

use crate::AssetServer;
use crate::scene::Scene;
use std::path::Path;

/// A UTF-8 text file (for example a WGSL shader or a config file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text(pub String);

/// A file's raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

/// A decoded image: tightly packed 8-bit RGBA rows, top row first. PNG and JPEG are
/// supported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

#[allow(clippy::unnecessary_wraps)] // Loaders share one signature.
fn load_bytes(bytes: &[u8], _: &Path) -> Result<Bytes, String> {
    Ok(Bytes(bytes.to_vec()))
}

fn load_text(bytes: &[u8], _: &Path) -> Result<Text, String> {
    String::from_utf8(bytes.to_vec())
        .map(Text)
        .map_err(|e| format!("not valid UTF-8: {e}"))
}

fn load_image(bytes: &[u8], _: &Path) -> Result<Image, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let rgba = image.to_rgba8();
    Ok(Image {
        width: rgba.width(),
        height: rgba.height(),
        pixels: rgba.into_raw(),
    })
}

fn load_scene(bytes: &[u8], _: &Path) -> Result<Scene, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("not valid UTF-8: {e}"))?;
    Scene::from_ron(text).map_err(|e| e.to_string())
}

pub(crate) fn register_builtin(server: &AssetServer) {
    server.register_loader(load_bytes);
    server.register_loader(load_text);
    server.register_loader(load_image);
    server.register_loader(load_scene);
}
