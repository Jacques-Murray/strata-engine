//! The demo's glTF model, a "beacon", generated here so the repository carries no third-party
//! art. `cargo run -p phase6_3d_scene -- --write-model` rewrites `assets/models/beacon.glb`.
//!
//! It exercises what the loader reads: a node hierarchy (the fins hang off the column), a
//! mirrored node (negative scale), meshes without tangents (generated on load), and three
//! materials: normal-mapped stone with packed occlusion/roughness/metallic, brushed bronze,
//! and a glowing lamp.

use std::fmt::Write as _;

use strata_app::strata_render::MeshData;
use strata_core::math::Vec3;

/// Where the model lives, relative to the example's folder.
pub const MODEL_PATH: &str = "assets/models/beacon.glb";

/// Texture size in pixels.
const SIZE: u32 = 128;

// ------------------------------------------------------------------- meshes

/// Reverses any triangle wound clockwise when seen from the side its vertex normals face,
/// so every face is front-facing (counter-clockwise) from outside.
fn orient(mesh: &mut MeshData) {
    let (positions, normals) = (&mesh.positions, &mesh.normals);
    for tri in mesh.indices.as_chunks_mut::<3>().0 {
        let corners = tri.map(|i| i as usize);
        let [p0, p1, p2] = corners.map(|i| Vec3::from_array(positions[i]));
        let facing: Vec3 = corners.iter().map(|&i| Vec3::from_array(normals[i])).sum();
        if (p1 - p0).cross(p2 - p0).dot(facing) < 0.0 {
            tri.swap(1, 2);
        }
    }
}

/// Adds a flat polygon (convex, corners in order) facing `normal`, with uvs projected onto
/// the plane.
fn polygon(mesh: &mut MeshData, corners: &[Vec3], normal: Vec3, uv_axes: [Vec3; 2]) {
    let base = u32::try_from(mesh.positions.len()).unwrap_or(u32::MAX);
    for &corner in corners {
        mesh.positions.push(corner.to_array());
        mesh.normals.push(normal.to_array());
        mesh.uvs
            .push([corner.dot(uv_axes[0]), 1.0 - corner.dot(uv_axes[1])]);
    }
    for i in 1..u32::try_from(corners.len()).unwrap_or(0) - 1 {
        mesh.indices
            .extend_from_slice(&[base, base + i, base + i + 1]);
    }
}

/// A capped cylinder along Y, centred on the origin.
#[allow(clippy::cast_precision_loss)] // Small segment counts.
fn cylinder(radius: f32, height: f32, segments: u32) -> MeshData {
    let mut mesh = MeshData::default();
    let half = height * 0.5;
    // The side: one ring at each end, with a seam vertex so the texture wraps once.
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let (sin, cos) = (t * std::f32::consts::TAU).sin_cos();
        for (y, v) in [(-half, 1.0), (half, 0.0)] {
            mesh.positions.push([cos * radius, y, sin * radius]);
            mesh.normals.push([cos, 0.0, sin]);
            mesh.uvs.push([t * 2.0, v]);
        }
    }
    for i in 0..segments {
        let (a, b) = (i * 2, i * 2 + 2);
        mesh.indices
            .extend_from_slice(&[a, a + 1, b, b, a + 1, b + 1]);
    }
    // The caps.
    for (y, normal) in [(half, Vec3::Y), (-half, Vec3::NEG_Y)] {
        let ring: Vec<Vec3> = (0..segments)
            .map(|i| {
                let (sin, cos) = (i as f32 / segments as f32 * std::f32::consts::TAU).sin_cos();
                Vec3::new(cos * radius, y, sin * radius)
            })
            .collect();
        polygon(&mut mesh, &ring, normal, [Vec3::X, Vec3::Z]);
    }
    orient(&mut mesh);
    mesh
}

/// A fin: a right-triangle prism standing on the XZ plane, reaching out along +X.
fn fin(reach: f32, height: f32, thickness: f32) -> MeshData {
    let mut mesh = MeshData::default();
    let t = thickness * 0.5;
    let corner = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
    let (inner, outer, top) = ([0.0, 0.0], [reach, 0.0], [0.0, height]);
    let at = |[x, y]: [f32; 2], z| corner(x, y, z);
    let slope = Vec3::new(height, reach, 0.0).normalize();
    let faces = [
        // Front and back.
        (vec![at(inner, t), at(outer, t), at(top, t)], Vec3::Z),
        (vec![at(inner, -t), at(top, -t), at(outer, -t)], Vec3::NEG_Z),
        // Bottom, inner side and the slope.
        (
            vec![at(inner, -t), at(outer, -t), at(outer, t), at(inner, t)],
            Vec3::NEG_Y,
        ),
        (
            vec![at(inner, -t), at(inner, t), at(top, t), at(top, -t)],
            Vec3::NEG_X,
        ),
        (
            vec![at(outer, -t), at(top, -t), at(top, t), at(outer, t)],
            slope,
        ),
    ];
    for (corners, normal) in faces {
        let side = if normal.z.abs() > 0.5 {
            Vec3::X
        } else {
            Vec3::Z
        };
        polygon(&mut mesh, &corners, normal, [side, Vec3::Y]);
    }
    orient(&mut mesh);
    mesh
}

/// A primitive without tangents (the loader generates them for normal-mapped materials).
fn without_tangents(mut mesh: MeshData) -> MeshData {
    mesh.tangents.clear();
    mesh
}

/// Box mapping: each face shows the texture at the same scale, `tile` units across,
/// projected along its normal's main axis with up the image pointing up.
fn box_mapped(mut mesh: MeshData, tile: f32) -> MeshData {
    for (uv, (position, normal)) in mesh
        .uvs
        .iter_mut()
        .zip(mesh.positions.iter().zip(&mesh.normals))
    {
        let [x, y, z] = *position;
        let axis = Vec3::from_array(*normal).abs();
        let projected = if axis.y >= axis.x && axis.y >= axis.z {
            [x, z]
        } else if axis.x >= axis.z {
            [z, -y]
        } else {
            [x, -y]
        };
        *uv = projected.map(|c| c / tile);
    }
    without_tangents(mesh)
}

// ------------------------------------------------------------------- textures

/// A repeatable hash of a pixel or cell, in `0..1`.
#[allow(clippy::cast_precision_loss)] // 24 bits are exact in an f32.
fn noise(x: u32, y: u32, seed: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ seed;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

/// Bricks: which brick a pixel is in, and how far it is from the mortar (0 in the mortar).
fn brick(x: u32, y: u32) -> ((u32, u32), f32) {
    const ROW: u32 = 32;
    const LENGTH: u32 = 64;
    const MORTAR: u32 = 3;
    let row = y / ROW;
    let shifted = (x + if row % 2 == 1 { LENGTH / 2 } else { 0 }) % SIZE;
    let column = shifted / LENGTH;
    let (u, v) = (shifted % LENGTH, y % ROW);
    let edge = u.min(LENGTH - 1 - u).min(v).min(ROW - 1 - v);
    #[allow(clippy::cast_precision_loss)] // Small distances.
    let inside = edge.saturating_sub(MORTAR) as f32;
    ((column, row), inside)
}

/// Brick height in `0..=1`: a bevel over the first four pixels from the mortar.
fn height(x: u32, y: u32) -> f32 {
    let (_, inside) = brick(x % SIZE, y % SIZE);
    (inside / 4.0).min(1.0) * 0.9 + noise(x % SIZE, y % SIZE, 7) * 0.1
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Clamped to 0..=1.
fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Pixels from `pixel(x, y) -> [r, g, b]`.
fn image(pixel: impl Fn(u32, u32) -> [f32; 3]) -> Vec<u8> {
    (0..SIZE * SIZE)
        .flat_map(|i| pixel(i % SIZE, i / SIZE).map(byte))
        .collect()
}

/// sRGB brick colour, each brick a slightly different shade.
fn stone_albedo() -> Vec<u8> {
    image(|x, y| {
        let ((column, row), inside) = brick(x, y);
        if inside <= 0.0 {
            return [0.36, 0.35, 0.33];
        }
        let shade = noise(column, row, 1) * 0.16 - 0.08 + noise(x, y, 2) * 0.06;
        [0.60 + shade, 0.50 + shade, 0.43 + shade]
    })
}

/// Tangent-space normals from the brick height (green up the image, as glTF wants).
fn stone_normals() -> Vec<u8> {
    image(|x, y| {
        let (left, right) = (height(x + SIZE - 1, y), height(x + 1, y));
        let (up, down) = (height(x, y + SIZE - 1), height(x, y + 1));
        // Slopes along +x (right) and up the image (−y).
        let strength = 2.0;
        let n = Vec3::new(-(right - left) * strength, -(up - down) * strength, 1.0).normalize();
        (n * 0.5 + 0.5).to_array()
    })
}

/// Occlusion (red), roughness (green) and metallic (blue), packed as glTF allows.
fn stone_orm() -> Vec<u8> {
    image(|x, y| {
        let h = height(x, y);
        [
            0.55 + 0.45 * h,
            0.95 - 0.15 * h + noise(x, y, 3) * 0.05,
            0.0,
        ]
    })
}

/// Brushed metal: roughness streaks running across the image.
#[allow(clippy::cast_precision_loss)] // Small coordinates.
fn bronze_orm() -> Vec<u8> {
    image(|x, y| {
        let streak = noise(0, y, 4) * 0.7 + noise(x / 16, y, 5) * 0.3;
        [1.0, 0.22 + streak * 0.22, 1.0]
    })
}

fn png(rgb: Vec<u8>) -> Vec<u8> {
    let image = image::RgbImage::from_raw(SIZE, SIZE, rgb).expect("SIZE × SIZE RGB pixels");
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("PNG encoding to memory cannot fail");
    bytes.into_inner()
}

// ------------------------------------------------------------------- glb

/// The binary chunk and the JSON arrays that point into it.
#[derive(Default)]
struct Glb {
    bin: Vec<u8>,
    views: Vec<String>,
    accessors: Vec<String>,
}

const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;

impl Glb {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        let offset = self.bin.len();
        self.bin.extend_from_slice(bytes);
        let target = target.map_or_else(String::new, |t| format!(r#", "target": {t}"#));
        self.views.push(format!(
            r#"{{ "buffer": 0, "byteOffset": {offset}, "byteLength": {}{target} }}"#,
            bytes.len()
        ));
        self.views.len() - 1
    }

    fn floats<const N: usize>(&mut self, data: &[[f32; N]], kind: &str, bounds: bool) -> usize {
        let bytes: Vec<u8> = data
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let view = self.view(&bytes, Some(ARRAY_BUFFER));
        let mut extra = String::new();
        if bounds {
            let fold = |f: fn(f32, f32) -> f32, start| {
                data.iter().fold([start; N], |acc, v| {
                    std::array::from_fn(|i| f(acc[i], v[i]))
                })
            };
            let (min, max) = (fold(f32::min, f32::MAX), fold(f32::max, f32::MIN));
            let _ = write!(extra, r#", "min": {min:?}, "max": {max:?}"#);
        }
        self.accessors.push(format!(
            r#"{{ "bufferView": {view}, "componentType": 5126, "count": {}, "type": "{kind}"{extra} }}"#,
            data.len()
        ));
        self.accessors.len() - 1
    }

    fn indices(&mut self, indices: &[u32]) -> usize {
        let small: Vec<u16> = indices
            .iter()
            .map(|&i| u16::try_from(i).expect("demo meshes have under 65,536 vertices"))
            .collect();
        let bytes: Vec<u8> = small.iter().flat_map(|i| i.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(ELEMENT_ARRAY_BUFFER));
        self.accessors.push(format!(
            r#"{{ "bufferView": {view}, "componentType": 5123, "count": {}, "type": "SCALAR" }}"#,
            indices.len()
        ));
        self.accessors.len() - 1
    }

    /// The JSON of a mesh with one primitive.
    fn mesh(&mut self, name: &str, mesh: &MeshData, material: usize) -> String {
        let position = self.floats(&mesh.positions, "VEC3", true);
        let normal = self.floats(&mesh.normals, "VEC3", false);
        let uv = self.floats(&mesh.uvs, "VEC2", false);
        let indices = self.indices(&mesh.indices);
        format!(
            r#"{{ "name": "{name}", "primitives": [{{ "attributes": {{ "POSITION": {position}, "NORMAL": {normal}, "TEXCOORD_0": {uv} }}, "indices": {indices}, "material": {material} }}] }}"#
        )
    }

    fn image(&mut self, name: &str, png: &[u8]) -> String {
        let view = self.view(png, None);
        format!(r#"{{ "name": "{name}", "bufferView": {view}, "mimeType": "image/png" }}"#)
    }

    /// Packs `json` and the binary chunk into a `.glb`.
    fn finish(mut self, json: &str) -> Vec<u8> {
        let mut json = json.as_bytes().to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        let total = 12 + 8 + json.len() + 8 + self.bin.len();
        let word = |n: usize| u32::try_from(n).expect("under 4 GiB").to_le_bytes();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&word(total));
        out.extend_from_slice(&word(json.len()));
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&json);
        out.extend_from_slice(&word(self.bin.len()));
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&self.bin);
        out
    }
}

/// The beacon as `.glb` bytes. The same every time.
#[must_use]
pub fn glb() -> Vec<u8> {
    let mut glb = Glb::default();
    let (stone, bronze, glow) = (0, 1, 2);
    let meshes = [
        glb.mesh(
            "Plinth",
            &box_mapped(MeshData::cuboid(Vec3::new(2.4, 0.6, 2.4)), 1.2),
            stone,
        ),
        glb.mesh("Column", &cylinder(0.3, 2.0, 32), bronze),
        glb.mesh(
            "Cap",
            &box_mapped(MeshData::cuboid(Vec3::new(1.0, 0.25, 1.0)), 1.2),
            stone,
        ),
        glb.mesh(
            "Lamp",
            &without_tangents(MeshData::uv_sphere(0.32, 32, 16)),
            glow,
        ),
        glb.mesh("Fin", &fin(0.8, 1.2, 0.1), bronze),
    ];
    let images = [
        glb.image("Stone albedo", &png(stone_albedo())),
        glb.image("Stone normals", &png(stone_normals())),
        glb.image("Stone ORM", &png(stone_orm())),
        glb.image("Bronze ORM", &png(bronze_orm())),
    ];
    let texture = |i: usize| format!(r#"{{ "source": {i}, "sampler": 0 }}"#);
    let textures: Vec<String> = (0..images.len()).map(texture).collect();

    let json = format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "Strata Engine phase6_3d_scene" }},
  "scene": 0,
  "scenes": [{{ "name": "Beacon", "nodes": [0] }}],
  "nodes": [
    {{ "name": "Beacon", "children": [1, 2, 5, 6] }},
    {{ "name": "Plinth", "mesh": 0, "translation": [0, 0.3, 0] }},
    {{ "name": "Column", "mesh": 1, "translation": [0, 1.6, 0], "children": [3, 4] }},
    {{ "name": "Fin", "mesh": 4, "translation": [0.25, -1.0, 0] }},
    {{ "name": "Fin (mirrored)", "mesh": 4, "translation": [-0.25, -1.0, 0], "scale": [-1, 1, 1] }},
    {{ "name": "Cap", "mesh": 2, "translation": [0, 2.725, 0] }},
    {{ "name": "Lamp", "mesh": 3, "translation": [0, 3.17, 0] }}
  ],
  "meshes": [{meshes}],
  "materials": [
    {{
      "name": "Stone",
      "pbrMetallicRoughness": {{
        "baseColorTexture": {{ "index": 0 }},
        "metallicFactor": 1.0,
        "roughnessFactor": 1.0,
        "metallicRoughnessTexture": {{ "index": 2 }}
      }},
      "normalTexture": {{ "index": 1 }},
      "occlusionTexture": {{ "index": 2 }}
    }},
    {{
      "name": "Bronze",
      "pbrMetallicRoughness": {{
        "baseColorFactor": [0.8, 0.5, 0.25, 1.0],
        "metallicFactor": 1.0,
        "roughnessFactor": 1.0,
        "metallicRoughnessTexture": {{ "index": 3 }}
      }}
    }},
    {{
      "name": "Glow",
      "pbrMetallicRoughness": {{
        "baseColorFactor": [0.05, 0.05, 0.05, 1.0],
        "metallicFactor": 0.0,
        "roughnessFactor": 0.4
      }},
      "emissiveFactor": [1.0, 0.75, 0.4]
    }}
  ],
  "textures": [{textures}],
  "samplers": [{{ "magFilter": 9729, "minFilter": 9729 }}],
  "images": [{images}],
  "accessors": [{accessors}],
  "bufferViews": [{views}],
  "buffers": [{{ "byteLength": {length} }}]
}}
"#,
        meshes = meshes.join(", "),
        textures = textures.join(", "),
        images = images.join(", "),
        accessors = glb.accessors.join(", "),
        views = glb.views.join(", "),
        length = glb.bin.len().next_multiple_of(4),
    );
    glb.finish(&json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_core::math::Vec2;

    #[test]
    #[allow(clippy::cast_precision_loss)] // Small vertex counts.
    fn generated_faces_point_outwards() {
        for mesh in [cylinder(0.5, 1.0, 12), fin(1.0, 1.0, 0.2)] {
            mesh.validate().unwrap();
            // The centre of each mesh is inside it, so every face points away from it.
            let centre = mesh
                .positions
                .iter()
                .map(|p| Vec3::from_array(*p))
                .sum::<Vec3>()
                / mesh.positions.len() as f32;
            for tri in mesh.indices.as_chunks::<3>().0 {
                let p = |i: u32| Vec3::from_array(mesh.positions[i as usize]);
                let normal = (p(tri[1]) - p(tri[0])).cross(p(tri[2]) - p(tri[0]));
                let middle = (p(tri[0]) + p(tri[1]) + p(tri[2])) / 3.0;
                assert!(normal.dot(middle - centre) > 0.0, "{tri:?}");
            }
        }
    }

    #[test]
    fn the_normal_map_is_flat_on_the_brick_faces() {
        let normals = stone_normals();
        // The middle of the first brick (well inside it) faces straight out.
        let i = ((16 * SIZE + 32) * 3) as usize;
        let n = Vec2::new(f32::from(normals[i]), f32::from(normals[i + 1])) / 255.0;
        assert!((n - Vec2::splat(0.5)).length() < 0.15, "{n}");
        assert!(normals[i + 2] > 200);
    }

    #[test]
    fn the_glb_is_deterministic() {
        assert_eq!(glb(), glb());
    }
}
