//! Lights for the 3D pass (FR-6.4): an ambient sky/ground term, directional lights and point
//! lights.
//!
//! Colours are linear RGB. Intensities are relative rather than photometric: a light of
//! intensity `1` lights a white matte surface facing it to full white. The shader tone maps
//! the result, so brighter scenes roll off instead of clipping.

use bytemuck::{Pod, Zeroable};
use strata_core::math::Vec3;

/// The most directional lights a frame uses; further ones are ignored.
pub const MAX_DIRECTIONAL_LIGHTS: usize = 4;
/// The most point lights a frame uses. When there are more, the ones nearest the camera are
/// kept.
pub const MAX_POINT_LIGHTS: usize = 32;

/// A light infinitely far away, such as the sun: every surface sees it from the same
/// direction.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct DirectionalLight {
    /// The direction the light travels in (from the light towards the scene). Need not be
    /// normalized; a zero vector disables the light.
    pub direction: Vec3,
    /// Linear RGB colour.
    pub color: [f32; 3],
    /// Brightness multiplier for `color`.
    pub intensity: f32,
}

impl Default for DirectionalLight {
    /// White sunlight from high up, slightly in front and to the right.
    fn default() -> Self {
        Self {
            direction: Vec3::new(-0.4, -0.8, -0.45),
            color: [1.0; 3],
            intensity: 1.0,
        }
    }
}

/// A light at a point, such as a lamp, shining equally in every direction and fading with
/// the square of the distance.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct PointLight {
    /// Where the light is.
    pub position: Vec3,
    /// Linear RGB colour.
    pub color: [f32; 3],
    /// Brightness multiplier for `color` at a distance of one unit.
    pub intensity: f32,
    /// Distance at which the light fades smoothly to nothing (as in glTF's
    /// `KHR_lights_punctual`); `0` or less means no limit.
    pub range: f32,
}

impl Default for PointLight {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            color: [1.0; 3],
            intensity: 10.0,
            range: 20.0,
        }
    }
}

/// Light that comes from everywhere: a blend from `ground` (facing down) to `sky` (facing
/// up). It stands in for light bounced around the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct AmbientLight {
    /// Linear RGB light from above.
    pub sky: [f32; 3],
    /// Linear RGB light from below.
    pub ground: [f32; 3],
}

impl Default for AmbientLight {
    /// A dim, cool sky over a dim, warm ground.
    fn default() -> Self {
        Self {
            sky: [0.32, 0.36, 0.42],
            ground: [0.14, 0.12, 0.10],
        }
    }
}

impl AmbientLight {
    /// No ambient light.
    pub const NONE: Self = Self {
        sky: [0.0; 3],
        ground: [0.0; 3],
    };
}

/// Every light in a frame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lights {
    /// The ambient term.
    pub ambient: AmbientLight,
    /// Directional lights; the first [`MAX_DIRECTIONAL_LIGHTS`] are used.
    pub directional: Vec<DirectionalLight>,
    /// Point lights; the [`MAX_POINT_LIGHTS`] nearest the camera are used.
    pub point: Vec<PointLight>,
}

impl Lights {
    /// The default ambient light and one [`DirectionalLight::default`] sun.
    #[must_use]
    pub fn sun() -> Self {
        Self {
            directional: vec![DirectionalLight::default()],
            ..Self::default()
        }
    }

    /// Removes every directional and point light, keeping the ambient term and the
    /// lists' capacity.
    pub fn clear(&mut self) {
        self.directional.clear();
        self.point.clear();
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct DirectionalLightRaw {
    /// Unit direction towards the light in `xyz`.
    to_light: [f32; 4],
    /// Colour × intensity in `rgb`.
    radiance: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct PointLightRaw {
    /// Position in `xyz`, range in `w` (`0` for none).
    position_range: [f32; 4],
    /// Colour × intensity in `rgb`.
    radiance: [f32; 4],
}

/// The lights as the mesh shader reads them (`@group(0) @binding(1)`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct LightsUniform {
    sky: [f32; 4],
    ground: [f32; 4],
    /// Directional and point light counts in `x` and `y`.
    counts: [u32; 4],
    directional: [DirectionalLightRaw; MAX_DIRECTIONAL_LIGHTS],
    point: [PointLightRaw; MAX_POINT_LIGHTS],
}

impl LightsUniform {
    /// Packs `lights` as seen from `eye`. `order` is scratch space for choosing the nearest
    /// point lights; it keeps its capacity between frames.
    #[allow(clippy::cast_possible_truncation)] // Counts are at most the small maxima.
    pub fn new(lights: &Lights, eye: Vec3, order: &mut Vec<(f32, usize)>) -> Self {
        let mut uniform = Self::zeroed();
        uniform.sky = rgb_w(lights.ambient.sky, 0.0);
        uniform.ground = rgb_w(lights.ambient.ground, 0.0);

        let mut directional = 0;
        for light in &lights.directional {
            if directional == MAX_DIRECTIONAL_LIGHTS {
                break;
            }
            let Some(to_light) = (-light.direction).try_normalize() else {
                continue;
            };
            uniform.directional[directional] = DirectionalLightRaw {
                to_light: to_light.extend(0.0).to_array(),
                radiance: rgb_w(scaled(light.color, light.intensity), 0.0),
            };
            directional += 1;
        }

        // Nearest first; equal distances keep submission order, so the choice is
        // deterministic.
        order.clear();
        order.extend(
            lights
                .point
                .iter()
                .enumerate()
                .map(|(i, light)| (light.position.distance_squared(eye), i)),
        );
        if order.len() > MAX_POINT_LIGHTS {
            order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            order.truncate(MAX_POINT_LIGHTS);
        }
        for (slot, &(_, i)) in order.iter().enumerate() {
            let light = &lights.point[i];
            uniform.point[slot] = PointLightRaw {
                position_range: light.position.extend(light.range.max(0.0)).to_array(),
                radiance: rgb_w(scaled(light.color, light.intensity), 0.0),
            };
        }

        uniform.counts = [directional as u32, order.len() as u32, 0, 0];
        uniform
    }
}

const fn rgb_w([r, g, b]: [f32; 3], w: f32) -> [f32; 4] {
    [r, g, b, w]
}

fn scaled(color: [f32; 3], intensity: f32) -> [f32; 3] {
    color.map(|c| c * intensity.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uniform_matches_the_shader_layout() {
        // 3 vec4s, then 4 × 32-byte directional and 32 × 32-byte point lights.
        assert_eq!(std::mem::size_of::<LightsUniform>(), 48 + 4 * 32 + 32 * 32);
    }

    #[test]
    fn directional_lights_point_back_at_the_light() {
        let lights = Lights {
            directional: vec![
                DirectionalLight {
                    direction: Vec3::new(0.0, -2.0, 0.0),
                    color: [1.0, 0.5, 0.25],
                    intensity: 2.0,
                },
                // A zero direction is skipped, not packed as NaN.
                DirectionalLight {
                    direction: Vec3::ZERO,
                    ..DirectionalLight::default()
                },
            ],
            ..Lights::default()
        };
        let uniform = LightsUniform::new(&lights, Vec3::ZERO, &mut Vec::new());
        assert_eq!(uniform.counts[0], 1);
        assert_eq!(uniform.directional[0].to_light, [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(uniform.directional[0].radiance, [2.0, 1.0, 0.5, 0.0]);
    }

    #[test]
    fn extra_directional_lights_are_ignored() {
        let lights = Lights {
            directional: vec![DirectionalLight::default(); MAX_DIRECTIONAL_LIGHTS + 3],
            ..Lights::default()
        };
        let uniform = LightsUniform::new(&lights, Vec3::ZERO, &mut Vec::new());
        assert_eq!(uniform.counts[0] as usize, MAX_DIRECTIONAL_LIGHTS);
    }

    #[test]
    #[allow(clippy::cast_precision_loss)] // Small indices.
    fn the_nearest_point_lights_are_kept() {
        let eye = Vec3::new(100.0, 0.0, 0.0);
        // Light i sits at x = i, so the ones with the largest x are nearest the eye.
        let lights = Lights {
            point: (0..MAX_POINT_LIGHTS + 8)
                .map(|i| PointLight {
                    position: Vec3::new(i as f32, 0.0, 0.0),
                    range: -1.0,
                    ..PointLight::default()
                })
                .collect(),
            ..Lights::default()
        };
        let mut order = Vec::new();
        let uniform = LightsUniform::new(&lights, eye, &mut order);
        assert_eq!(uniform.counts[1] as usize, MAX_POINT_LIGHTS);
        let mut xs: Vec<f32> = uniform.point.iter().map(|p| p.position_range[0]).collect();
        xs.sort_by(f32::total_cmp);
        assert!((xs[0] - 8.0).abs() < f32::EPSILON, "{xs:?}");
        // A negative range is packed as "no limit".
        assert!(uniform.point.iter().all(|p| p.position_range[3] == 0.0));
    }

    #[test]
    fn few_point_lights_keep_their_order_and_negative_intensity_is_dark() {
        let lights = Lights {
            point: vec![
                PointLight {
                    position: Vec3::X,
                    intensity: -3.0,
                    ..PointLight::default()
                },
                PointLight {
                    position: Vec3::Y,
                    ..PointLight::default()
                },
            ],
            ..Lights::sun()
        };
        let uniform = LightsUniform::new(&lights, Vec3::ZERO, &mut Vec::new());
        assert_eq!(uniform.counts, [1, 2, 0, 0]);
        assert_eq!(uniform.point[0].position_range, [1.0, 0.0, 0.0, 20.0]);
        assert_eq!(uniform.point[0].radiance, [0.0; 4]);
        assert_eq!(uniform.point[1].position_range[1], 1.0);
    }
}
