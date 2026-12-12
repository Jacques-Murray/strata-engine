//! Models: groups of meshes drawn together, such as an uploaded glTF scene (FR-6.3).
//!
//! A [`Model`] is plain data: the meshes and materials it uses (already on the GPU) and where
//! each sits relative to the model's origin. Draw it at any transform with
//! [`Model::draws`].

use strata_core::math::Mat4;

use crate::mesh::{BoundingSphere, MeshId};
use crate::renderer3d::{MaterialId, MeshDraw};

/// Opaque handle to a [`Model`] stored by the app (see `strata_app`'s `Models` resource); a
/// runtime id like [`MeshId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct ModelId(pub u32);

/// A component that draws a whole model at the entity's `Transform3D`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct ModelInstance {
    /// The model.
    pub model: ModelId,
}

/// One mesh of a [`Model`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPart {
    /// The mesh.
    pub mesh: MeshId,
    /// Its material.
    pub material: MaterialId,
    /// From the mesh to the model's origin (for a glTF scene, the node's world transform).
    pub transform: Mat4,
    /// The mesh's own bounding sphere.
    pub bounds: BoundingSphere,
    /// The index of the scene node it came from, if any.
    pub node: Option<usize>,
}

/// Meshes drawn together.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    /// The meshes, in scene order.
    pub parts: Vec<ModelPart>,
}

impl Model {
    /// The draws that show the model with its origin at `transform`.
    pub fn draws(&self, transform: Mat4) -> impl Iterator<Item = MeshDraw> + '_ {
        self.parts.iter().map(move |part| MeshDraw {
            mesh: part.mesh,
            material: part.material,
            transform: transform * part.transform,
        })
    }

    /// A sphere enclosing every part, in the model's space; `None` for an empty model.
    #[must_use]
    pub fn bounding_sphere(&self) -> Option<BoundingSphere> {
        let spheres: Vec<BoundingSphere> = self
            .parts
            .iter()
            .map(|part| part.bounds.transformed(&part.transform))
            .collect();
        let first = *spheres.first()?;
        // Grow a sphere around each in turn: not the smallest, but always enclosing.
        Some(spheres[1..].iter().fold(first, |acc, s| {
            let offset = s.center - acc.center;
            let distance = offset.length();
            if distance + s.radius <= acc.radius {
                acc
            } else if distance + acc.radius <= s.radius {
                *s
            } else {
                let radius = (distance + acc.radius + s.radius) * 0.5;
                let center = acc.center + offset * ((radius - acc.radius) / distance);
                BoundingSphere { center, radius }
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_core::math::Vec3;

    fn part(x: f32, radius: f32) -> ModelPart {
        ModelPart {
            mesh: MeshId(0),
            material: MaterialId(0),
            transform: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
            bounds: BoundingSphere {
                center: Vec3::ZERO,
                radius,
            },
            node: None,
        }
    }

    #[test]
    fn draws_put_each_part_under_the_model_transform() {
        let model = Model {
            parts: vec![part(1.0, 1.0), part(-2.0, 1.0)],
        };
        let at =
            Mat4::from_translation(Vec3::new(0.0, 10.0, 0.0)) * Mat4::from_scale(Vec3::splat(2.0));
        let origins: Vec<Vec3> = model
            .draws(at)
            .map(|d| d.transform.w_axis.truncate())
            .collect();
        assert_eq!(
            origins,
            [Vec3::new(2.0, 10.0, 0.0), Vec3::new(-4.0, 10.0, 0.0)]
        );
    }

    #[test]
    fn the_bounding_sphere_encloses_every_part() {
        assert_eq!(Model::default().bounding_sphere(), None);
        let parts = vec![part(3.0, 1.0), part(-3.0, 2.0), part(0.0, 0.5)];
        let model = Model { parts };
        let sphere = model.bounding_sphere().unwrap();
        for p in &model.parts {
            let s = p.bounds.transformed(&p.transform);
            assert!(
                (s.center - sphere.center).length() + s.radius <= sphere.radius + 1e-5,
                "{s:?} outside {sphere:?}"
            );
        }
        // From x = −5 to x = 4: radius 4.5 around x = −0.5.
        assert!((sphere.radius - 4.5).abs() < 1e-5);
        assert!((sphere.center.x + 0.5).abs() < 1e-5);
    }
}
