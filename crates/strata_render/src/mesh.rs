//! CPU-side triangle meshes: vertex data, primitives, tangent generation and bounds
//! (FR-6.3).
//!
//! A [`MeshData`] holds separate attribute arrays (positions, normals, uvs, tangents) and a
//! `u32` index list of counter-clockwise triangles. [`RenderContext::create_mesh`] interleaves
//! them into [`Vertex3D`]s on the GPU.
//!
//! [`RenderContext::create_mesh`]: crate::RenderContext::create_mesh

use bytemuck::{Pod, Zeroable};
use std::f32::consts::{PI, TAU};
use strata_core::math::{Mat4, Vec2, Vec3};

/// Opaque handle to a mesh uploaded with
/// [`RenderContext::create_mesh`](crate::RenderContext::create_mesh).
///
/// Like [`TextureId`](crate::TextureId), it is a runtime id: it is only meaningful for the
/// meshes created in this run, in the same order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct MeshId(pub u32);

/// One interleaved vertex as the 3D pipeline reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct Vertex3D {
    /// Object-space position.
    pub position: [f32; 3],
    /// Object-space unit normal.
    pub normal: [f32; 3],
    /// Texture coordinate (origin top-left, as in glTF).
    pub uv: [f32; 2],
    /// Object-space unit tangent, pointing along +u, in `xyz`; `w` is `±1`, the handedness
    /// of the bitangent `w * cross(normal, tangent)`, which points up the image (along −v),
    /// as in glTF.
    pub tangent: [f32; 4],
}

impl Vertex3D {
    const ATTRIBUTES: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x4,
    ];

    /// The vertex buffer layout (locations 0–3).
    #[must_use]
    pub const fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// A sphere enclosing a mesh, used for frustum culling (FR-6.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundingSphere {
    /// Centre.
    pub center: Vec3,
    /// Radius; `0` for an empty mesh.
    pub radius: f32,
}

impl BoundingSphere {
    /// The sphere around `self` after `transform`: the centre is transformed and the radius
    /// grows by the largest axis scale, so the result still encloses the transformed mesh.
    #[must_use]
    pub fn transformed(&self, transform: &Mat4) -> Self {
        let max_scale = transform
            .x_axis
            .truncate()
            .length_squared()
            .max(transform.y_axis.truncate().length_squared())
            .max(transform.z_axis.truncate().length_squared())
            .sqrt();
        Self {
            center: transform.transform_point3(self.center),
            radius: self.radius * max_scale,
        }
    }
}

/// Why a [`MeshData`] cannot be uploaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeshError {
    /// The mesh has no vertices or no triangles.
    Empty,
    /// An attribute array is not as long as `positions`.
    AttributeLength {
        /// The attribute (`"normals"`, `"uvs"` or `"tangents"`).
        attribute: &'static str,
        /// Its length.
        len: usize,
        /// The number of positions.
        expected: usize,
    },
    /// The index count is not a multiple of three.
    NotTriangles(usize),
    /// An index points past the last vertex.
    IndexOutOfRange {
        /// The index.
        index: u32,
        /// The number of vertices.
        vertices: usize,
    },
}

impl std::fmt::Display for MeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("the mesh has no triangles"),
            Self::AttributeLength {
                attribute,
                len,
                expected,
            } => write!(f, "the mesh has {len} {attribute} for {expected} positions"),
            Self::NotTriangles(n) => write!(f, "{n} indices do not make whole triangles"),
            Self::IndexOutOfRange { index, vertices } => {
                write!(f, "index {index} is out of range for {vertices} vertices")
            }
        }
    }
}

impl std::error::Error for MeshError {}

/// A triangle mesh on the CPU.
///
/// `normals`, `uvs` and `tangents` are either empty or as long as `positions`. Missing
/// normals and tangents can be filled in with [`MeshData::compute_normals`] and
/// [`MeshData::generate_tangents`]; [`MeshData::vertices`] fills any still missing with
/// defaults.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshData {
    /// Vertex positions.
    pub positions: Vec<[f32; 3]>,
    /// Vertex normals.
    pub normals: Vec<[f32; 3]>,
    /// Texture coordinates.
    pub uvs: Vec<[f32; 2]>,
    /// Tangents with handedness in `w` (see [`Vertex3D::tangent`]).
    pub tangents: Vec<[f32; 4]>,
    /// Counter-clockwise triangles, three indices each.
    pub indices: Vec<u32>,
}

impl MeshData {
    /// Checks attribute lengths and indices.
    ///
    /// # Errors
    /// Returns the first problem found.
    pub fn validate(&self) -> Result<(), MeshError> {
        let vertices = self.positions.len();
        if vertices == 0 || self.indices.is_empty() {
            return Err(MeshError::Empty);
        }
        for (attribute, len) in [
            ("normals", self.normals.len()),
            ("uvs", self.uvs.len()),
            ("tangents", self.tangents.len()),
        ] {
            if len != 0 && len != vertices {
                return Err(MeshError::AttributeLength {
                    attribute,
                    len,
                    expected: vertices,
                });
            }
        }
        if !self.indices.len().is_multiple_of(3) {
            return Err(MeshError::NotTriangles(self.indices.len()));
        }
        if let Some(&index) = self.indices.iter().find(|&&i| i as usize >= vertices) {
            return Err(MeshError::IndexOutOfRange { index, vertices });
        }
        Ok(())
    }

    /// The number of triangles.
    #[must_use]
    pub const fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// The smallest sphere around the axis-aligned bounding box of the positions (a cheap,
    /// slightly loose fit).
    #[must_use]
    pub fn bounding_sphere(&self) -> BoundingSphere {
        let mut points = self.positions.iter().map(|&p| Vec3::from_array(p));
        let Some(first) = points.next() else {
            return BoundingSphere {
                center: Vec3::ZERO,
                radius: 0.0,
            };
        };
        let (min, max) = points.fold((first, first), |(min, max), p| (min.min(p), max.max(p)));
        let center = (min + max) * 0.5;
        let radius = self
            .positions
            .iter()
            .map(|&p| Vec3::from_array(p).distance_squared(center))
            .fold(0.0, f32::max)
            .sqrt();
        BoundingSphere { center, radius }
    }

    /// Replaces `normals` with smooth vertex normals: each vertex gets the area-weighted
    /// average of the faces that use it. glTF asks for flat normals when a mesh has none;
    /// for those, give each face its own vertices first.
    pub fn compute_normals(&mut self) {
        let mut normals = vec![Vec3::ZERO; self.positions.len()];
        for tri in self.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| i as usize);
            let (Some(&pa), Some(&pb), Some(&pc)) = (
                self.positions.get(a),
                self.positions.get(b),
                self.positions.get(c),
            ) else {
                continue;
            };
            let [pa, pb, pc] = [pa, pb, pc].map(Vec3::from_array);
            // The cross product's length is twice the area: larger faces weigh more.
            let face = (pb - pa).cross(pc - pa);
            for i in [a, b, c] {
                normals[i] += face;
            }
        }
        self.normals = normals
            .into_iter()
            .map(|n| n.try_normalize().unwrap_or(Vec3::Y).to_array())
            .collect();
    }

    /// Fills `tangents` with `MikkTSpace` tangents (the convention normal maps are baked in)
    /// from the positions, normals and uvs. Computes normals first if there are none. Leaves
    /// the tangents empty if the mesh has no uvs, since tangents follow the texture's axes.
    pub fn generate_tangents(&mut self) {
        if self.uvs.len() != self.positions.len() || self.validate().is_err() {
            return;
        }
        if self.normals.len() != self.positions.len() {
            self.compute_normals();
        }
        self.tangents = vec![[1.0, 0.0, 0.0, 1.0]; self.positions.len()];
        let mut geometry = TangentGeometry { mesh: self };
        // The error type has no variants yet; should one appear, the defaults above stay.
        if let Err(e) = bevy_mikktspace::generate_tangents(&mut geometry) {
            log::warn!("Tangent generation failed: {e}");
        }
    }

    /// Interleaves the attributes into GPU vertices. Missing normals default to `+Y`, uvs to
    /// `(0, 0)`, and tangents to `+X` with positive handedness.
    #[must_use]
    pub fn vertices(&self) -> Vec<Vertex3D> {
        (0..self.positions.len())
            .map(|i| Vertex3D {
                position: self.positions[i],
                normal: self.normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
                uv: self.uvs.get(i).copied().unwrap_or_default(),
                tangent: self
                    .tangents
                    .get(i)
                    .copied()
                    .unwrap_or([1.0, 0.0, 0.0, 1.0]),
            })
            .collect()
    }

    /// An axis-aligned box centred on the origin, with one face (four vertices) per side so
    /// edges stay sharp. Each face maps the whole texture.
    #[must_use]
    pub fn cuboid(size: Vec3) -> Self {
        let h = size * 0.5;
        // (normal, u axis, v axis): u runs left to right and v top to bottom when the face
        // is seen from outside.
        let faces = [
            (Vec3::X, Vec3::NEG_Z, Vec3::NEG_Y),
            (Vec3::NEG_X, Vec3::Z, Vec3::NEG_Y),
            (Vec3::Y, Vec3::X, Vec3::Z),
            (Vec3::NEG_Y, Vec3::X, Vec3::NEG_Z),
            (Vec3::Z, Vec3::X, Vec3::NEG_Y),
            (Vec3::NEG_Z, Vec3::NEG_X, Vec3::NEG_Y),
        ];
        let mut mesh = Self::default();
        for (normal, u, v) in faces {
            let base = u32::try_from(mesh.positions.len()).unwrap_or(u32::MAX);
            for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let p = (normal + u * su + v * sv) * h;
                mesh.positions.push(p.to_array());
                mesh.normals.push(normal.to_array());
                mesh.uvs
                    .push([f32::midpoint(su, 1.0), f32::midpoint(sv, 1.0)]);
            }
            // (−u, −v), (+u, −v), (+u, +v): counter-clockwise seen from outside, because
            // u × v points into the face; so the winding goes the other way round.
            mesh.indices
                .extend_from_slice(&[base, base + 2, base + 1, base, base + 3, base + 2]);
        }
        mesh.generate_tangents();
        mesh
    }

    /// A sphere of `radius` centred on the origin, with `sectors` slices around the Y axis
    /// (at least 3) and `stacks` from pole to pole (at least 2). The texture wraps around
    /// once, `u` following the slices and `v` running from the top pole down.
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // Segment counts are small.
    pub fn uv_sphere(radius: f32, sectors: u32, stacks: u32) -> Self {
        let sectors = sectors.max(3);
        let stacks = stacks.max(2);
        let mut mesh = Self::default();
        for stack in 0..=stacks {
            let v = stack as f32 / stacks as f32;
            let polar = v * PI;
            for sector in 0..=sectors {
                let u = sector as f32 / sectors as f32;
                let azimuth = u * TAU;
                let normal = Vec3::new(
                    polar.sin() * azimuth.sin(),
                    polar.cos(),
                    polar.sin() * azimuth.cos(),
                );
                mesh.positions.push((normal * radius).to_array());
                mesh.normals.push(normal.to_array());
                mesh.uvs.push([u, v]);
                // d(position)/du, which is undefined at the poles: use the azimuth direction.
                let tangent = Vec3::new(azimuth.cos(), 0.0, -azimuth.sin());
                mesh.tangents.push(tangent.extend(1.0).to_array());
            }
        }
        let row = sectors + 1;
        for stack in 0..stacks {
            for sector in 0..sectors {
                let a = stack * row + sector;
                let b = a + row;
                // a is above b; going a → b → a+1 turns counter-clockwise seen from outside.
                if stack != 0 {
                    mesh.indices.extend_from_slice(&[a, b, a + 1]);
                }
                if stack != stacks - 1 {
                    mesh.indices.extend_from_slice(&[a + 1, b, b + 1]);
                }
            }
        }
        // Analytic tangents are exact here; MikkTSpace would give the same up to rounding.
        mesh
    }

    /// A flat square of side `size` in the XZ plane, facing +Y, split into
    /// `subdivisions × subdivisions` quads (at least one). The texture is repeated `uv_scale`
    /// times along each side (with a repeating sampler).
    #[must_use]
    #[allow(clippy::cast_precision_loss)] // Subdivision counts are small.
    pub fn plane(size: f32, subdivisions: u32, uv_scale: f32) -> Self {
        let n = subdivisions.max(1);
        let mut mesh = Self::default();
        for row in 0..=n {
            for col in 0..=n {
                let t = Vec2::new(col as f32, row as f32) / n as f32;
                let p = (t - 0.5) * size;
                mesh.positions.push([p.x, 0.0, p.y]);
                mesh.normals.push([0.0, 1.0, 0.0]);
                mesh.uvs.push((t * uv_scale).to_array());
                mesh.tangents.push([1.0, 0.0, 0.0, 1.0]);
            }
        }
        let row = n + 1;
        for r in 0..n {
            for c in 0..n {
                let a = r * row + c;
                let b = a + row;
                // a = (x, z), b = (x, z + 1): a → b → a+1 is counter-clockwise from above.
                mesh.indices
                    .extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
            }
        }
        mesh
    }
}

/// Feeds a [`MeshData`] to `MikkTSpace`, one triangle per face.
struct TangentGeometry<'a> {
    mesh: &'a mut MeshData,
}

impl TangentGeometry<'_> {
    fn index(&self, face: usize, vert: usize) -> usize {
        self.mesh.indices[face * 3 + vert] as usize
    }
}

impl bevy_mikktspace::Geometry for TangentGeometry<'_> {
    fn num_faces(&self) -> usize {
        self.mesh.indices.len() / 3
    }

    fn num_vertices_of_face(&self, _face: usize) -> usize {
        3
    }

    fn position(&self, face: usize, vert: usize) -> [f32; 3] {
        self.mesh.positions[self.index(face, vert)]
    }

    fn normal(&self, face: usize, vert: usize) -> [f32; 3] {
        self.mesh.normals[self.index(face, vert)]
    }

    fn tex_coord(&self, face: usize, vert: usize) -> [f32; 2] {
        // MikkTSpace's bitangent follows +v; glTF's points up the image (−v, since its uv
        // origin is the top-left corner). Flipping v here gives glTF's handedness, the same
        // as tangents exported by tools whose v axis points up.
        let [u, v] = self.mesh.uvs[self.index(face, vert)];
        [u, 1.0 - v]
    }

    fn set_tangent(
        &mut self,
        tangent_space: Option<bevy_mikktspace::TangentSpace>,
        face: usize,
        vert: usize,
    ) {
        // A degenerate face with no neighbours gets no tangent; keep the default.
        if let Some(space) = tangent_space {
            let index = self.index(face, vert);
            self.mesh.tangents[index] = space.tangent_encoded();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v3(a: [f32; 3]) -> Vec3 {
        Vec3::from_array(a)
    }

    /// Every triangle's geometric normal agrees with its vertex normals, so it is wound
    /// counter-clockwise when seen from the side its normals face.
    fn assert_outward_winding(mesh: &MeshData) {
        for tri in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| v3(mesh.positions[i as usize]));
            let face = (b - a).cross(c - a);
            let normal = v3(mesh.normals[tri[0] as usize])
                + v3(mesh.normals[tri[1] as usize])
                + v3(mesh.normals[tri[2] as usize]);
            assert!(face.dot(normal) > 0.0, "triangle {tri:?} is wound inwards");
        }
    }

    /// Tangents are unit length, perpendicular to the normal, and point along +u.
    fn assert_tangents_follow_u(mesh: &MeshData) {
        assert_eq!(mesh.tangents.len(), mesh.positions.len());
        for (i, t) in mesh.tangents.iter().enumerate() {
            let tangent = Vec3::new(t[0], t[1], t[2]);
            assert!((tangent.length() - 1.0).abs() < 1e-3, "vertex {i}: {t:?}");
            assert!(tangent.dot(v3(mesh.normals[i])).abs() < 1e-3, "vertex {i}");
            assert!(
                (t[3].abs() - 1.0).abs() < f32::EPSILON,
                "vertex {i}: w = {}",
                t[3]
            );
        }
        for tri in mesh.indices.chunks_exact(3) {
            let [i0, i1, i2] = [tri[0], tri[1], tri[2]].map(|i| i as usize);
            let (p0, p1, p2) = (
                v3(mesh.positions[i0]),
                v3(mesh.positions[i1]),
                v3(mesh.positions[i2]),
            );
            let [u0, u1, u2] = [i0, i1, i2].map(|i| Vec2::from_array(mesh.uvs[i]));
            // Solve dP = T du + B dv for T on this triangle.
            let (e1, e2) = (p1 - p0, p2 - p0);
            let (d1, d2) = (u1 - u0, u2 - u0);
            let det = d1.x * d2.y - d2.x * d1.y;
            if det.abs() < 1e-8 {
                continue;
            }
            let face_tangent = (e1 * d2.y - e2 * d1.y) / det;
            let face_bitangent = (e2 * d1.x - e1 * d2.x) / det;
            let t = mesh.tangents[i0];
            let tangent = Vec3::new(t[0], t[1], t[2]);
            assert!(
                tangent.dot(face_tangent) > 0.0,
                "triangle {tri:?}: tangent {t:?} against +u {face_tangent}"
            );
            // glTF: w * cross(normal, tangent) points up the image, along −v.
            let bitangent = v3(mesh.normals[i0]).cross(tangent) * t[3];
            assert!(
                bitangent.dot(face_bitangent) < 0.0,
                "triangle {tri:?}: bitangent {bitangent} against +v {face_bitangent}"
            );
        }
    }

    #[test]
    fn cuboid_faces_are_outward_with_tangents() {
        let mesh = MeshData::cuboid(Vec3::new(2.0, 4.0, 6.0));
        mesh.validate().unwrap();
        assert_eq!(mesh.positions.len(), 24);
        assert_eq!(mesh.triangle_count(), 12);
        assert_outward_winding(&mesh);
        assert_tangents_follow_u(&mesh);
        let sphere = mesh.bounding_sphere();
        assert_eq!(sphere.center, Vec3::ZERO);
        assert!((sphere.radius - Vec3::new(1.0, 2.0, 3.0).length()).abs() < 1e-5);
    }

    #[test]
    fn sphere_and_plane_are_outward_with_tangents() {
        let sphere = MeshData::uv_sphere(2.0, 16, 8);
        sphere.validate().unwrap();
        assert_eq!(sphere.positions.len(), 17 * 9);
        // Two triangles per quad, one at each pole cap.
        assert_eq!(sphere.triangle_count(), 16 * (8 * 2 - 2));
        assert_outward_winding(&sphere);
        assert_tangents_follow_u(&sphere);
        assert!((sphere.bounding_sphere().radius - 2.0).abs() < 1e-4);

        let plane = MeshData::plane(10.0, 4, 2.0);
        plane.validate().unwrap();
        assert_eq!(plane.triangle_count(), 32);
        assert_outward_winding(&plane);
        assert_tangents_follow_u(&plane);
        assert_eq!(plane.uvs.last(), Some(&[2.0, 2.0]));
    }

    #[test]
    fn mikktspace_matches_the_analytic_tangents() {
        let mut plane = MeshData::plane(4.0, 2, 1.0);
        let analytic = std::mem::take(&mut plane.tangents);
        plane.generate_tangents();
        for (got, want) in plane.tangents.iter().zip(&analytic) {
            for k in 0..4 {
                assert!((got[k] - want[k]).abs() < 1e-5, "{got:?} vs {want:?}");
            }
        }
        // A mirrored texture flips the bitangent's handedness.
        for uv in &mut plane.uvs {
            uv[1] = -uv[1];
        }
        plane.generate_tangents();
        assert!(plane.tangents.iter().all(|t| t[3] < 0.0));
    }

    #[test]
    fn missing_attributes_are_computed_or_defaulted() {
        let mut mesh = MeshData::cuboid(Vec3::ONE);
        let expected = mesh.normals.clone();
        // Split faces keep their flat normals when recomputed.
        mesh.compute_normals();
        for (got, want) in mesh.normals.iter().zip(&expected) {
            assert!(v3(*got).distance(v3(*want)) < 1e-6);
        }

        let mut bare = MeshData {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
            indices: vec![0, 1, 2],
            ..MeshData::default()
        };
        // No uvs: no tangents.
        bare.generate_tangents();
        assert!(bare.tangents.is_empty() && bare.normals.is_empty());
        let vertices = bare.vertices();
        assert_eq!(vertices[1].normal, [0.0, 1.0, 0.0]);
        assert_eq!(vertices[1].tangent, [1.0, 0.0, 0.0, 1.0]);
        bare.compute_normals();
        assert_eq!(bare.normals, vec![[0.0, 1.0, 0.0]; 3]);
    }

    #[test]
    fn validation_reports_bad_meshes() {
        assert_eq!(MeshData::default().validate(), Err(MeshError::Empty));
        let mut mesh = MeshData::cuboid(Vec3::ONE);
        mesh.uvs.pop();
        assert!(matches!(
            mesh.validate(),
            Err(MeshError::AttributeLength {
                attribute: "uvs",
                ..
            })
        ));
        let mut mesh = MeshData::cuboid(Vec3::ONE);
        mesh.indices.pop();
        assert_eq!(mesh.validate(), Err(MeshError::NotTriangles(35)));
        let mut mesh = MeshData::cuboid(Vec3::ONE);
        mesh.indices[0] = 99;
        assert_eq!(
            mesh.validate(),
            Err(MeshError::IndexOutOfRange {
                index: 99,
                vertices: 24
            })
        );
        assert!(mesh.validate().unwrap_err().to_string().contains("99"));
    }

    #[test]
    fn transformed_bounds_cover_scale_and_translation() {
        let sphere = BoundingSphere {
            center: Vec3::new(1.0, 0.0, 0.0),
            radius: 2.0,
        };
        let m = Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 3.0, 2.0),
            strata_core::math::Quat::from_rotation_z(PI / 2.0),
            Vec3::new(0.0, 0.0, 5.0),
        );
        let moved = sphere.transformed(&m);
        assert!(moved.center.distance(Vec3::new(0.0, 1.0, 5.0)) < 1e-5);
        assert!((moved.radius - 6.0).abs() < 1e-5);
    }
}
