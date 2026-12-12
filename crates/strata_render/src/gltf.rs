//! glTF 2.0 loading (FR-6.3), behind the `gltf` feature.
//!
//! [`GltfModel::load`] reads a `.gltf` (with its `.bin` buffers and images, or with them
//! embedded as data URIs) or a `.glb` into plain CPU data: decoded RGBA8 images, materials,
//! triangle meshes and the node hierarchy. [`RenderContext::create_model`] then uploads it
//! and flattens the hierarchy into a [`Model`].
//!
//! What is read:
//!
//! - Triangle lists, strips and fans with positions, normals, tangents, the first uv set and
//!   `u8`/`u16`/`u32` indices. Missing normals are computed flat, as the specification asks;
//!   missing tangents are generated with `MikkTSpace` when the material has a normal map.
//! - Metallic-roughness materials: every factor, and the base colour, metallic-roughness,
//!   normal, occlusion and emissive textures (PNG or JPEG).
//! - The default scene's node tree, with translation/rotation/scale or matrix transforms.
//!
//! Not supported yet: points and lines (skipped), uv sets other than the first, skins,
//! morph targets, animations, cameras, lights, alpha blending (meshes draw opaque) and
//! double-sided materials (back faces are culled). These are skipped, with a warning where
//! the result would look different.
//!
//! [`RenderContext::create_model`]: crate::RenderContext::create_model

use std::collections::HashMap;
use std::path::Path;

use gltf::mesh::Mode;
use strata_core::Transform3D;
use strata_core::math::{Mat4, Quat, Vec3};

use crate::mesh::{BoundingSphere, MeshData};
use crate::model::{Model, ModelPart};
use crate::renderer3d::{Material, MaterialId};
use crate::texture::{ColorSpace, SamplerFilter, TextureId};
use crate::{MeshId, RenderContext};

/// Why a glTF asset could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GltfError(pub String);

impl std::fmt::Display for GltfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GltfError {}

fn error(e: impl std::fmt::Display) -> GltfError {
    GltfError(e.to_string())
}

/// A decoded image, as tightly packed RGBA8 rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GltfImage {
    /// The image's name in the file.
    pub name: Option<String>,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

/// The images a material uses, by index into [`GltfModel::images`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GltfTextures {
    /// Base colour (sRGB).
    pub base_color: Option<usize>,
    /// Roughness in green, metallic in blue (linear).
    pub metallic_roughness: Option<usize>,
    /// Tangent-space normals (linear).
    pub normal: Option<usize>,
    /// Ambient occlusion in red (linear).
    pub occlusion: Option<usize>,
    /// Emissive colour (sRGB).
    pub emissive: Option<usize>,
}

/// A material.
#[derive(Debug, Clone, PartialEq)]
pub struct GltfMaterial {
    /// The material's name in the file.
    pub name: Option<String>,
    /// Its factors. The texture fields are `None`: the images are in `textures` until upload.
    pub factors: Material,
    /// The images it uses.
    pub textures: GltfTextures,
    /// How its textures are filtered: nearest if the base colour texture's sampler asks for
    /// it, linear otherwise.
    pub filter: SamplerFilter,
}

impl GltfMaterial {
    /// glTF's default material, for primitives without one: white, fully metallic and fully
    /// rough.
    #[must_use]
    pub fn gltf_default() -> Self {
        Self {
            name: None,
            factors: Material::color([1.0; 4]).with_metallic_roughness(1.0, 1.0),
            textures: GltfTextures::default(),
            filter: SamplerFilter::Linear,
        }
    }
}

/// One part of a mesh with its own material.
#[derive(Debug, Clone, PartialEq)]
pub struct GltfPrimitive {
    /// The triangles.
    pub mesh: MeshData,
    /// Index into [`GltfModel::materials`]; `None` for glTF's default material.
    pub material: Option<usize>,
}

/// A mesh: one or more primitives drawn together.
#[derive(Debug, Clone, PartialEq)]
pub struct GltfMesh {
    /// The mesh's name in the file.
    pub name: Option<String>,
    /// Its triangle primitives.
    pub primitives: Vec<GltfPrimitive>,
}

/// A node in the scene hierarchy.
#[derive(Debug, Clone, PartialEq)]
pub struct GltfNode {
    /// The node's name in the file.
    pub name: Option<String>,
    /// Relative to its parent.
    pub transform: Transform3D,
    /// Index into [`GltfModel::meshes`].
    pub mesh: Option<usize>,
    /// Indices into [`GltfModel::nodes`].
    pub children: Vec<usize>,
}

/// A loaded glTF asset: everything needed to draw its default scene, on the CPU.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GltfModel {
    /// Every image, decoded.
    pub images: Vec<GltfImage>,
    /// Every material.
    pub materials: Vec<GltfMaterial>,
    /// Every mesh.
    pub meshes: Vec<GltfMesh>,
    /// Every node.
    pub nodes: Vec<GltfNode>,
    /// The nodes at the top of the scene drawn: the default scene (or the first, or every
    /// node without a parent if there are no scenes).
    pub roots: Vec<usize>,
}

impl GltfModel {
    /// Reads a `.gltf` or `.glb` file. Relative paths inside it (buffers, images) are
    /// resolved against the file's folder.
    ///
    /// # Errors
    /// Returns a [`GltfError`] if the file cannot be read or is not valid glTF, a buffer or
    /// image cannot be loaded or decoded, or a mesh is malformed.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, GltfError> {
        let path = path.as_ref();
        let in_file = |e: GltfError| GltfError(format!("{}: {e}", path.display()));
        let bytes = std::fs::read(path).map_err(|e| in_file(error(e)))?;
        Self::from_slice(&bytes, path.parent()).map_err(in_file)
    }

    /// Reads a `.gltf` or `.glb` from memory. Relative paths inside it are resolved against
    /// `base`; with `None`, only data URIs and the `.glb` binary chunk can be used.
    ///
    /// # Errors
    /// As [`GltfModel::load`].
    pub fn from_slice(bytes: &[u8], base: Option<&Path>) -> Result<Self, GltfError> {
        let gltf::Gltf { document, blob } = gltf::Gltf::from_slice(bytes).map_err(error)?;
        let buffers = gltf::import_buffers(&document, base, blob).map_err(error)?;
        let images = gltf::import_images(&document, base, &buffers).map_err(error)?;

        let images = document
            .images()
            .zip(images)
            .map(|(image, data)| {
                Ok(GltfImage {
                    name: image.name().map(str::to_owned),
                    width: data.width,
                    height: data.height,
                    pixels: to_rgba8(&data)?,
                })
            })
            .collect::<Result<Vec<_>, GltfError>>()?;

        let materials: Vec<GltfMaterial> = document.materials().map(read_material).collect();

        let meshes = document
            .meshes()
            .map(|mesh| {
                let name = mesh.name().map(str::to_owned);
                let label = name.clone().unwrap_or_else(|| format!("#{}", mesh.index()));
                let mut primitives = Vec::new();
                for primitive in mesh.primitives() {
                    let material = primitive.material().index();
                    let normal_mapped = material
                        .and_then(|m| materials.get(m))
                        .is_some_and(|m| m.textures.normal.is_some());
                    let read = read_primitive(&primitive, &buffers, normal_mapped)
                        .map_err(|e| GltfError(format!("mesh {label}: {e}")))?;
                    if let Some(mesh) = read {
                        primitives.push(GltfPrimitive { mesh, material });
                    }
                }
                if mesh.weights().is_some() || primitive_has_targets(&mesh) {
                    log::warn!("glTF mesh {label}: morph targets are not supported");
                }
                Ok(GltfMesh { name, primitives })
            })
            .collect::<Result<Vec<_>, GltfError>>()?;

        let nodes: Vec<GltfNode> = document
            .nodes()
            .map(|node| {
                if node.skin().is_some() {
                    log::warn!(
                        "glTF node {}: skins are not supported; drawn in its bind pose",
                        node.name().unwrap_or("?")
                    );
                }
                let (translation, rotation, scale) = node.transform().decomposed();
                GltfNode {
                    name: node.name().map(str::to_owned),
                    transform: Transform3D {
                        translation: Vec3::from_array(translation),
                        rotation: Quat::from_array(rotation),
                        scale: Vec3::from_array(scale),
                    },
                    mesh: node.mesh().map(|m| m.index()),
                    children: node.children().map(|c| c.index()).collect(),
                }
            })
            .collect();

        let roots = match document
            .default_scene()
            .or_else(|| document.scenes().next())
        {
            Some(scene) => scene.nodes().map(|n| n.index()).collect(),
            None => parentless(&nodes),
        };

        Ok(Self {
            images,
            materials,
            meshes,
            nodes,
            roots,
        })
    }

    /// Each node's transform relative to the scene's origin, or `None` for nodes outside
    /// the scene drawn. A node reached twice (which valid glTF never has) keeps its first
    /// placement.
    #[must_use]
    pub fn world_transforms(&self) -> Vec<Option<Mat4>> {
        let mut world = vec![None; self.nodes.len()];
        let mut stack: Vec<(usize, Mat4)> = self
            .roots
            .iter()
            .rev()
            .map(|&root| (root, Mat4::IDENTITY))
            .collect();
        while let Some((index, parent)) = stack.pop() {
            let Some(node) = self.nodes.get(index) else {
                continue;
            };
            if world[index].is_some() {
                continue;
            }
            let matrix = parent * node.transform.matrix();
            world[index] = Some(matrix);
            stack.extend(node.children.iter().rev().map(|&child| (child, matrix)));
        }
        world
    }
}

fn primitive_has_targets(mesh: &gltf::Mesh<'_>) -> bool {
    mesh.primitives().any(|p| p.morph_targets().len() > 0)
}

/// Nodes no other node lists as a child.
fn parentless(nodes: &[GltfNode]) -> Vec<usize> {
    let mut has_parent = vec![false; nodes.len()];
    for node in nodes {
        for &child in &node.children {
            if let Some(flag) = has_parent.get_mut(child) {
                *flag = true;
            }
        }
    }
    (0..nodes.len()).filter(|&i| !has_parent[i]).collect()
}

#[allow(clippy::needless_pass_by_value)] // `gltf::Material` is a small borrowing view.
fn read_material(material: gltf::Material<'_>) -> GltfMaterial {
    let label = material.name().unwrap_or("?").to_owned();
    let image = |texture: gltf::Texture<'_>, tex_coord: u32| {
        if tex_coord != 0 {
            log::warn!(
                "glTF material {label}: uv set {tex_coord} is not supported; using the first"
            );
        }
        texture.source().index()
    };
    let pbr = material.pbr_metallic_roughness();
    let base_color = pbr.base_color_texture();
    let filter = match base_color
        .as_ref()
        .and_then(|info| info.texture().sampler().mag_filter())
    {
        Some(gltf::texture::MagFilter::Nearest) => SamplerFilter::Nearest,
        _ => SamplerFilter::Linear,
    };
    let normal = material.normal_texture();
    let occlusion = material.occlusion_texture();
    let textures = GltfTextures {
        base_color: base_color.map(|t| image(t.texture(), t.tex_coord())),
        metallic_roughness: pbr
            .metallic_roughness_texture()
            .map(|t| image(t.texture(), t.tex_coord())),
        normal: normal.as_ref().map(|t| image(t.texture(), t.tex_coord())),
        occlusion: occlusion
            .as_ref()
            .map(|t| image(t.texture(), t.tex_coord())),
        emissive: material
            .emissive_texture()
            .map(|t| image(t.texture(), t.tex_coord())),
    };
    if material.alpha_mode() == gltf::material::AlphaMode::Blend {
        log::warn!("glTF material {label}: alpha blending is not supported; drawn opaque");
    }
    if material.double_sided() {
        log::warn!(
            "glTF material {label}: double-sided materials are not supported; back faces are culled"
        );
    }
    let mut factors = Material::color(pbr.base_color_factor())
        .with_metallic_roughness(pbr.metallic_factor(), pbr.roughness_factor())
        .with_emissive(material.emissive_factor());
    factors.normal_scale = normal
        .as_ref()
        .map_or(1.0, gltf::material::NormalTexture::scale);
    factors.occlusion_strength = occlusion
        .as_ref()
        .map_or(1.0, gltf::material::OcclusionTexture::strength);
    GltfMaterial {
        name: material.name().map(str::to_owned),
        factors,
        textures,
        filter,
    }
}

/// Reads one primitive as a triangle mesh; `Ok(None)` for points, lines and primitives
/// without a whole triangle.
fn read_primitive(
    primitive: &gltf::Primitive<'_>,
    buffers: &[gltf::buffer::Data],
    normal_mapped: bool,
) -> Result<Option<MeshData>, String> {
    let mode = primitive.mode();
    if !matches!(
        mode,
        Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
    ) {
        log::warn!("glTF {mode:?} primitives are not supported; skipped");
        return Ok(None);
    }
    let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(|data| &data.0[..]));
    let positions: Vec<[f32; 3]> = reader
        .read_positions()
        .ok_or("a primitive has no positions")?
        .collect();
    let count = u32::try_from(positions.len()).map_err(|_| "too many vertices")?;
    let indices: Vec<u32> = reader
        .read_indices()
        .map_or_else(|| (0..count).collect(), |i| i.into_u32().collect());
    let indices = match mode {
        Mode::TriangleStrip => strip_to_list(&indices),
        Mode::TriangleFan => fan_to_list(&indices),
        _ => indices,
    };
    let mut mesh = MeshData {
        positions,
        normals: reader
            .read_normals()
            .map(Iterator::collect)
            .unwrap_or_default(),
        uvs: reader
            .read_tex_coords(0)
            .map(|uvs| uvs.into_f32().collect())
            .unwrap_or_default(),
        tangents: reader
            .read_tangents()
            .map(Iterator::collect)
            .unwrap_or_default(),
        indices,
    };
    match mesh.validate() {
        Ok(()) => {}
        Err(crate::MeshError::Empty) => {
            log::warn!("glTF primitive without triangles; skipped");
            return Ok(None);
        }
        Err(e) => return Err(e.to_string()),
    }
    if mesh.normals.is_empty() {
        // Flat shading: give every triangle its own vertices, then their shared normal.
        mesh = unweld(&mesh);
        mesh.compute_normals();
    }
    if normal_mapped && mesh.tangents.is_empty() {
        mesh.generate_tangents();
    }
    Ok(Some(mesh))
}

/// Triangle `i` of a strip is `(i, i + 1 + i % 2, i + 2 − i % 2)`, keeping every triangle's
/// winding.
fn strip_to_list(strip: &[u32]) -> Vec<u32> {
    (0..strip.len().saturating_sub(2))
        .flat_map(|i| {
            let odd = i % 2;
            [strip[i], strip[i + 1 + odd], strip[i + 2 - odd]]
        })
        .collect()
}

/// Triangle `i` of a fan is `(i + 1, i + 2, 0)`.
fn fan_to_list(fan: &[u32]) -> Vec<u32> {
    (0..fan.len().saturating_sub(2))
        .flat_map(|i| [fan[i + 1], fan[i + 2], fan[0]])
        .collect()
}

/// The same triangles with no vertex shared between them. Normals are dropped, to be
/// computed per face; tangents too, since they belong with the normals.
fn unweld(mesh: &MeshData) -> MeshData {
    let pick = |values: &[[f32; 2]]| -> Vec<[f32; 2]> {
        if values.is_empty() {
            Vec::new()
        } else {
            mesh.indices.iter().map(|&i| values[i as usize]).collect()
        }
    };
    MeshData {
        positions: mesh
            .indices
            .iter()
            .map(|&i| mesh.positions[i as usize])
            .collect(),
        normals: Vec::new(),
        uvs: pick(&mesh.uvs),
        tangents: Vec::new(),
        indices: (0..u32::try_from(mesh.indices.len()).unwrap_or(u32::MAX)).collect(),
    }
}

/// Converts a decoded image to RGBA8. Greyscale becomes grey RGB; 16-bit channels keep their
/// high byte; float channels are clamped to `0..=1`.
fn to_rgba8(data: &gltf::image::Data) -> Result<Vec<u8>, GltfError> {
    use gltf::image::Format;
    let pixels = &data.pixels;
    let u16_high = |chunk: &[u8]| u16::from_ne_bytes([chunk[0], chunk[1]]).to_be_bytes()[0];
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Clamped to 0..=255.
    let f32_byte = |chunk: &[u8]| {
        let value = f32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let rgba: Vec<u8> = match data.format {
        Format::R8 => pixels.iter().flat_map(|&l| [l, l, l, 255]).collect(),
        Format::R8G8 => pixels
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        Format::R8G8B8 => pixels
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        Format::R8G8B8A8 => pixels.clone(),
        Format::R16 => pixels
            .chunks_exact(2)
            .flat_map(|p| {
                let l = u16_high(p);
                [l, l, l, 255]
            })
            .collect(),
        Format::R16G16 => pixels
            .chunks_exact(4)
            .flat_map(|p| {
                let l = u16_high(&p[..2]);
                [l, l, l, u16_high(&p[2..])]
            })
            .collect(),
        Format::R16G16B16 => pixels
            .chunks_exact(6)
            .flat_map(|p| {
                [
                    u16_high(&p[..2]),
                    u16_high(&p[2..4]),
                    u16_high(&p[4..]),
                    255,
                ]
            })
            .collect(),
        Format::R16G16B16A16 => pixels.chunks_exact(2).map(u16_high).collect(),
        Format::R32G32B32FLOAT => pixels
            .chunks_exact(12)
            .flat_map(|p| {
                [
                    f32_byte(&p[..4]),
                    f32_byte(&p[4..8]),
                    f32_byte(&p[8..]),
                    255,
                ]
            })
            .collect(),
        Format::R32G32B32A32FLOAT => pixels.chunks_exact(4).map(f32_byte).collect(),
    };
    let expected = u64::from(data.width) * u64::from(data.height) * 4;
    if rgba.len() as u64 == expected {
        Ok(rgba)
    } else {
        Err(GltfError(format!(
            "a {}x{} image decoded to {} bytes",
            data.width,
            data.height,
            rgba.len()
        )))
    }
}

/// What [`upload`] needs from the GPU, so the upload logic can be tested without one.
pub(crate) trait ModelTarget {
    fn texture(
        &mut self,
        image: &GltfImage,
        filter: SamplerFilter,
        space: ColorSpace,
    ) -> Result<TextureId, String>;
    fn material(&mut self, material: Material) -> Result<MaterialId, String>;
    fn mesh(&mut self, mesh: &MeshData) -> Result<(MeshId, BoundingSphere), String>;
}

impl ModelTarget for RenderContext {
    fn texture(
        &mut self,
        image: &GltfImage,
        filter: SamplerFilter,
        space: ColorSpace,
    ) -> Result<TextureId, String> {
        let (width, height, label) = (image.width, image.height, image.name.as_deref());
        match space {
            ColorSpace::Srgb => {
                self.create_texture_rgba8(width, height, &image.pixels, filter, label)
            }
            ColorSpace::Linear => {
                self.create_linear_texture_rgba8(width, height, &image.pixels, filter, label)
            }
        }
    }

    fn material(&mut self, material: Material) -> Result<MaterialId, String> {
        self.create_material(material)
    }

    fn mesh(&mut self, mesh: &MeshData) -> Result<(MeshId, BoundingSphere), String> {
        let id = self.create_mesh(mesh)?;
        Ok((id, mesh.bounding_sphere()))
    }
}

/// Uploads `model`'s default scene: the images its materials use (once per colour space),
/// its materials and meshes (once each, and only those the scene uses), and one
/// [`ModelPart`] per primitive of every node with a mesh.
pub(crate) fn upload(target: &mut impl ModelTarget, model: &GltfModel) -> Result<Model, String> {
    let mut textures: HashMap<(usize, ColorSpace), TextureId> = HashMap::new();
    let mut materials: HashMap<Option<usize>, MaterialId> = HashMap::new();
    let mut meshes: HashMap<usize, Vec<(MeshId, BoundingSphere, Option<usize>)>> = HashMap::new();
    let mut parts = Vec::new();

    for (node_index, world) in model.world_transforms().into_iter().enumerate() {
        let (Some(world), Some(mesh_index)) = (world, model.nodes[node_index].mesh) else {
            continue;
        };
        let Some(gltf_mesh) = model.meshes.get(mesh_index) else {
            return Err(format!("node {node_index} names missing mesh {mesh_index}"));
        };
        let uploaded = match meshes.entry(mesh_index) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => entry.insert(
                gltf_mesh
                    .primitives
                    .iter()
                    .map(|p| {
                        let (id, bounds) = target.mesh(&p.mesh)?;
                        Ok((id, bounds, p.material))
                    })
                    .collect::<Result<Vec<_>, String>>()?,
            ),
        };
        for &(mesh, bounds, material_index) in uploaded.iter() {
            let material = if let Some(&id) = materials.get(&material_index) {
                id
            } else {
                let id = upload_material(target, model, material_index, &mut textures)?;
                materials.insert(material_index, id);
                id
            };
            parts.push(ModelPart {
                mesh,
                material,
                transform: world,
                bounds,
                node: Some(node_index),
            });
        }
    }
    Ok(Model { parts })
}

fn upload_material(
    target: &mut impl ModelTarget,
    model: &GltfModel,
    index: Option<usize>,
    textures: &mut HashMap<(usize, ColorSpace), TextureId>,
) -> Result<MaterialId, String> {
    let default = GltfMaterial::gltf_default();
    let gltf_material = match index {
        Some(i) => model
            .materials
            .get(i)
            .ok_or_else(|| format!("missing material {i}"))?,
        None => &default,
    };
    let mut texture = |image: Option<usize>, space| -> Result<Option<TextureId>, String> {
        let Some(image) = image else { return Ok(None) };
        if let Some(&id) = textures.get(&(image, space)) {
            return Ok(Some(id));
        }
        let data = model
            .images
            .get(image)
            .ok_or_else(|| format!("missing image {image}"))?;
        let id = target.texture(data, gltf_material.filter, space)?;
        textures.insert((image, space), id);
        Ok(Some(id))
    };
    let images = gltf_material.textures;
    let material = Material {
        base_color_texture: texture(images.base_color, ColorSpace::Srgb)?,
        metallic_roughness_texture: texture(images.metallic_roughness, ColorSpace::Linear)?,
        normal_texture: texture(images.normal, ColorSpace::Linear)?,
        occlusion_texture: texture(images.occlusion, ColorSpace::Linear)?,
        emissive_texture: texture(images.emissive, ColorSpace::Srgb)?,
        ..gltf_material.factors
    };
    target.material(material)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packs `json` and `bin` into a `.glb`.
    fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut json = json.as_bytes().to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bin = bin.to_vec();
        bin.resize(bin.len().next_multiple_of(4), 0);
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total);
        let u32_le = |n: usize| u32::try_from(n).unwrap().to_le_bytes();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&u32_le(total));
        out.extend_from_slice(&u32_le(json.len()));
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&json);
        out.extend_from_slice(&u32_le(bin.len()));
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin);
        out
    }

    fn floats(values: &[f32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// A 2×1 RGB PNG: red, then blue.
    fn png() -> Vec<u8> {
        let image = image::RgbImage::from_raw(2, 1, vec![255, 0, 0, 0, 0, 255]).unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    /// A unit quad facing +Z (positions and uvs, no normals, `u16` indices) under a
    /// translated root node, a normal-mapped material, and a node outside the scene.
    fn quad_glb() -> Vec<u8> {
        let mut bin = floats(&[
            0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, // positions
            0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0, // uvs
        ]);
        bin.extend([0u16, 1, 2, 2, 1, 3].iter().flat_map(|i| i.to_le_bytes()));
        let png = png();
        let png_offset = bin.len();
        bin.extend_from_slice(&png);
        let json = format!(
            r#"{{
            "asset": {{ "version": "2.0" }},
            "scene": 0,
            "scenes": [{{ "nodes": [0] }}],
            "nodes": [
                {{ "name": "Root", "translation": [0, 2, 0], "children": [1] }},
                {{ "name": "Quad", "mesh": 0, "scale": [2, 2, 2] }},
                {{ "name": "Unused", "mesh": 0 }}
            ],
            "meshes": [{{ "name": "Quad", "primitives": [{{
                "attributes": {{ "POSITION": 0, "TEXCOORD_0": 1 }},
                "indices": 2,
                "material": 0
            }}] }}],
            "materials": [{{
                "name": "Painted",
                "pbrMetallicRoughness": {{
                    "baseColorFactor": [1, 0.5, 0.5, 1],
                    "metallicFactor": 0.25,
                    "roughnessFactor": 0.75,
                    "baseColorTexture": {{ "index": 0 }}
                }},
                "normalTexture": {{ "index": 0, "scale": 0.5 }},
                "emissiveFactor": [0.1, 0.2, 0.3]
            }}],
            "textures": [{{ "source": 0, "sampler": 0 }}],
            "samplers": [{{ "magFilter": 9728 }}],
            "images": [{{ "name": "Swatch", "bufferView": 3, "mimeType": "image/png" }}],
            "accessors": [
                {{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3",
                   "min": [0, 0, 0], "max": [1, 1, 0] }},
                {{ "bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC2" }},
                {{ "bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR" }}
            ],
            "bufferViews": [
                {{ "buffer": 0, "byteOffset": 0, "byteLength": 48 }},
                {{ "buffer": 0, "byteOffset": 48, "byteLength": 32 }},
                {{ "buffer": 0, "byteOffset": 80, "byteLength": 12 }},
                {{ "buffer": 0, "byteOffset": {png_offset}, "byteLength": {} }}
            ],
            "buffers": [{{ "byteLength": {} }}]
        }}"#,
            png.len(),
            bin.len().next_multiple_of(4),
        );
        glb(&json, &bin)
    }

    #[test]
    fn a_glb_loads_images_materials_meshes_and_nodes() {
        let model = GltfModel::from_slice(&quad_glb(), None).unwrap();

        assert_eq!(model.images.len(), 1);
        let image = &model.images[0];
        assert_eq!(
            (image.name.as_deref(), image.width, image.height),
            (Some("Swatch"), 2, 1)
        );
        assert_eq!(image.pixels, [255, 0, 0, 255, 0, 0, 255, 255]);

        let material = &model.materials[0];
        assert_eq!(material.name.as_deref(), Some("Painted"));
        assert_eq!(material.factors.base_color, [1.0, 0.5, 0.5, 1.0]);
        assert_eq!(
            (material.factors.metallic, material.factors.roughness),
            (0.25, 0.75)
        );
        assert_eq!(material.factors.normal_scale, 0.5);
        assert_eq!(material.factors.emissive, [0.1, 0.2, 0.3]);
        assert_eq!(material.factors.base_color_texture, None);
        assert_eq!(material.textures.base_color, Some(0));
        assert_eq!(material.textures.normal, Some(0));
        assert_eq!(material.textures.metallic_roughness, None);
        assert_eq!(material.filter, SamplerFilter::Nearest);

        let primitive = &model.meshes[0].primitives[0];
        assert_eq!(primitive.material, Some(0));
        let mesh = &primitive.mesh;
        // No normals in the file: flat normals, so the two triangles share no vertices.
        assert_eq!(mesh.positions.len(), 6);
        assert_eq!(mesh.indices, [0, 1, 2, 3, 4, 5]);
        assert!(
            mesh.normals
                .iter()
                .all(|n| Vec3::from_array(*n).abs_diff_eq(Vec3::Z, 1e-6))
        );
        assert_eq!(mesh.uvs[3], [0.0, 0.0]);
        // The material has a normal map, so tangents were generated: along +u, which is +x.
        assert_eq!(mesh.tangents.len(), 6);
        assert!(mesh.tangents.iter().all(|t| (t[0] - 1.0).abs() < 1e-5));

        assert_eq!(model.roots, [0]);
        assert_eq!(model.nodes[0].children, [1]);
        assert_eq!(model.nodes[1].mesh, Some(0));
        let world = model.world_transforms();
        let expected =
            Mat4::from_translation(Vec3::new(0.0, 2.0, 0.0)) * Mat4::from_scale(Vec3::splat(2.0));
        assert!(world[1].unwrap().abs_diff_eq(expected, 1e-6));
        // In the file, but not in the scene.
        assert_eq!(world[2], None);
    }

    #[test]
    fn a_gltf_reads_external_buffers_next_to_it() {
        let dir = tempfile::tempdir().unwrap();
        // A strip of two triangles with normals and no material; a line primitive and a strip
        // too short for a triangle, both skipped.
        let mut bin = floats(&[
            0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, // positions
        ]);
        bin.extend(floats(&[0.0, 0.0, 1.0].repeat(4)));
        std::fs::write(dir.path().join("strip.bin"), &bin).unwrap();
        let json = r#"{
            "asset": { "version": "2.0" },
            "nodes": [{ "mesh": 0 }],
            "meshes": [{ "primitives": [
                { "attributes": { "POSITION": 0, "NORMAL": 1 }, "mode": 5 },
                { "attributes": { "POSITION": 0 }, "mode": 1 },
                { "attributes": { "POSITION": 2 }, "mode": 5 }
            ] }],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3",
                  "min": [0, 0, 0], "max": [1, 1, 0] },
                { "bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC3" },
                { "bufferView": 0, "componentType": 5126, "count": 2, "type": "VEC3",
                  "min": [0, 0, 0], "max": [1, 0, 0] }
            ],
            "bufferViews": [
                { "buffer": 0, "byteOffset": 0, "byteLength": 48 },
                { "buffer": 0, "byteOffset": 48, "byteLength": 48 }
            ],
            "buffers": [{ "uri": "strip.bin", "byteLength": 96 }]
        }"#;
        let path = dir.path().join("strip.gltf");
        std::fs::write(&path, json).unwrap();

        let model = GltfModel::load(&path).unwrap();
        // No scenes: every parentless node is a root.
        assert_eq!(model.roots, [0]);
        let primitives = &model.meshes[0].primitives;
        assert_eq!(
            primitives.len(),
            1,
            "the line and the short strip are skipped"
        );
        assert_eq!(primitives[0].mesh.indices, [0, 1, 2, 1, 3, 2]);
        assert_eq!(
            primitives[0].mesh.normals.len(),
            4,
            "normals are kept, not recomputed"
        );
        assert!(
            primitives[0].mesh.tangents.is_empty(),
            "no normal map, no tangents"
        );
        assert_eq!(primitives[0].material, None);

        // Without the folder, the external buffer cannot be found.
        let err = GltfModel::from_slice(json.as_bytes(), None).unwrap_err();
        assert_ne!(err.0, "");
        let err = GltfModel::load(dir.path().join("missing.glb")).unwrap_err();
        assert!(err.0.contains("missing.glb"), "{err}");
    }

    #[test]
    fn strips_and_fans_become_lists_with_the_same_winding() {
        assert_eq!(strip_to_list(&[0, 1, 2, 3, 4]), [0, 1, 2, 1, 3, 2, 2, 3, 4]);
        assert_eq!(fan_to_list(&[0, 1, 2, 3]), [1, 2, 0, 2, 3, 0]);
        assert_eq!(strip_to_list(&[0, 1]), [] as [u32; 0]);
        assert_eq!(fan_to_list(&[]), [] as [u32; 0]);
    }

    #[test]
    fn images_of_every_format_become_rgba8() {
        use gltf::image::Format;
        let data = |format, pixels: Vec<u8>| gltf::image::Data {
            pixels,
            format,
            width: 1,
            height: 1,
        };
        let cases = [
            (data(Format::R8, vec![7]), [7, 7, 7, 255]),
            (data(Format::R8G8, vec![7, 9]), [7, 7, 7, 9]),
            (data(Format::R8G8B8, vec![1, 2, 3]), [1, 2, 3, 255]),
            (
                data(Format::R16, 0xAB12_u16.to_ne_bytes().to_vec()),
                [0xAB, 0xAB, 0xAB, 255],
            ),
            (
                data(
                    Format::R32G32B32A32FLOAT,
                    [2.0_f32, 0.5, -1.0, 1.0]
                        .iter()
                        .flat_map(|v| v.to_ne_bytes())
                        .collect(),
                ),
                [255, 128, 0, 255],
            ),
        ];
        for (image, expected) in cases {
            assert_eq!(to_rgba8(&image).unwrap(), expected, "{:?}", image.format);
        }
        assert!(to_rgba8(&data(Format::R8G8B8, vec![1, 2])).is_err());
    }

    /// Records what an upload asks the GPU for.
    #[derive(Default)]
    struct Recorder {
        textures: Vec<(usize, ColorSpace)>,
        materials: Vec<Material>,
        meshes: usize,
    }

    impl ModelTarget for Recorder {
        fn texture(
            &mut self,
            image: &GltfImage,
            _: SamplerFilter,
            space: ColorSpace,
        ) -> Result<TextureId, String> {
            self.textures.push((image.width as usize, space));
            Ok(TextureId(u32::try_from(self.textures.len() - 1).unwrap()))
        }

        fn material(&mut self, material: Material) -> Result<MaterialId, String> {
            self.materials.push(material);
            Ok(MaterialId(u32::try_from(self.materials.len() - 1).unwrap()))
        }

        fn mesh(&mut self, mesh: &MeshData) -> Result<(MeshId, BoundingSphere), String> {
            self.meshes += 1;
            Ok((
                MeshId(u32::try_from(self.meshes - 1).unwrap()),
                mesh.bounding_sphere(),
            ))
        }
    }

    #[test]
    fn upload_shares_meshes_and_materials_and_converts_texture_colour_spaces() {
        let mut model = GltfModel::from_slice(&quad_glb(), None).unwrap();
        // Put the unused node in the scene too: two nodes now share mesh 0.
        model.roots.push(2);
        let mut recorder = Recorder::default();
        let uploaded = upload(&mut recorder, &model).unwrap();

        assert_eq!(recorder.meshes, 1, "a mesh used twice is uploaded once");
        assert_eq!(recorder.materials.len(), 1);
        // The one image is both the base colour (sRGB) and the normal map (linear).
        assert_eq!(
            recorder.textures,
            [(2, ColorSpace::Srgb), (2, ColorSpace::Linear)]
        );
        let material = recorder.materials[0];
        assert_eq!(material.base_color_texture, Some(TextureId(0)));
        assert_eq!(material.normal_texture, Some(TextureId(1)));
        assert_eq!(material.roughness, 0.75);

        let nodes: Vec<_> = uploaded.parts.iter().map(|p| p.node).collect();
        assert_eq!(nodes, [Some(1), Some(2)]);
        assert_eq!(uploaded.parts[1].transform, Mat4::IDENTITY);
        assert!((uploaded.parts[0].transform.w_axis.y - 2.0).abs() < 1e-6);
    }

    #[test]
    fn primitives_without_a_material_get_gltfs_default() {
        let model = GltfModel {
            meshes: vec![GltfMesh {
                name: None,
                primitives: vec![GltfPrimitive {
                    mesh: MeshData::cuboid(Vec3::ONE),
                    material: None,
                }],
            }],
            nodes: vec![GltfNode {
                name: None,
                transform: Transform3D::IDENTITY,
                mesh: Some(0),
                children: Vec::new(),
            }],
            roots: vec![0],
            ..GltfModel::default()
        };
        let mut recorder = Recorder::default();
        upload(&mut recorder, &model).unwrap();
        let material = recorder.materials[0];
        assert_eq!((material.metallic, material.roughness), (1.0, 1.0));

        // A node naming a mesh that does not exist is an error, not a panic.
        let mut broken = model;
        broken.nodes[0].mesh = Some(5);
        assert!(upload(&mut Recorder::default(), &broken).is_err());
    }
}
