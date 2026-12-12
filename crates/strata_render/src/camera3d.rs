//! The 3D perspective camera, its frustum, and orbit and fly controllers (FR-6.1, FR-6.5).
//!
//! The controllers take plain numbers (pixels the mouse moved, scroll lines, a movement
//! direction), so they work with any input source: map `strata_input` state, or anything
//! else, onto them.

use bytemuck::{Pod, Zeroable};
use strata_core::math::{Mat4, Quat, Vec2, Vec3, Vec4};

use crate::mesh::BoundingSphere;

/// A right-handed perspective camera (Y up, looking along its local −Z) with `0..1` clip
/// depth, as `wgpu` expects.
#[derive(Debug, Clone, PartialEq)]
pub struct Camera3D {
    /// World position of the eye.
    pub position: Vec3,
    /// Orientation; the camera looks along `rotation * −Z`.
    pub rotation: Quat,
    /// Vertical field of view in radians, kept within `(0, π)`.
    pub fov_y: f32,
    /// Distance to the near clip plane (> 0).
    pub near: f32,
    /// Distance to the far clip plane (> `near`).
    pub far: f32,
    /// Viewport size in physical pixels, for the aspect ratio and screen conversions.
    pub viewport: Vec2,
}

impl Default for Camera3D {
    fn default() -> Self {
        Self {
            position: Vec3::new(0.0, 0.0, 5.0),
            rotation: Quat::IDENTITY,
            fov_y: 60f32.to_radians(),
            near: 0.1,
            far: 1000.0,
            viewport: Vec2::new(1.0, 1.0),
        }
    }
}

impl Camera3D {
    /// A camera at `position` looking at `target`, with +Y up.
    #[must_use]
    pub fn looking_at(position: Vec3, target: Vec3) -> Self {
        let mut camera = Self {
            position,
            ..Self::default()
        };
        camera.look_at(target, Vec3::Y);
        camera
    }

    /// Turns the camera to face `target`, keeping its up axis as close to `up` as possible.
    /// Does nothing if `target` is at the camera or straight along `up`.
    pub fn look_at(&mut self, target: Vec3, up: Vec3) {
        self.rotation = strata_core::Transform3D::from_translation(self.position)
            .with_rotation(self.rotation)
            .looking_at(target, up)
            .rotation;
    }

    /// Updates the viewport when the window is resized. Zero sizes (a minimised window) are
    /// clamped to one pixel.
    #[allow(clippy::cast_precision_loss)] // Exact for all dimensions below 2^24 px.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.viewport = Vec2::new(width.max(1) as f32, height.max(1) as f32);
    }

    /// Width divided by height.
    #[must_use]
    pub fn aspect_ratio(&self) -> f32 {
        self.viewport.x.max(1.0) / self.viewport.y.max(1.0)
    }

    /// The direction the camera looks.
    #[must_use]
    pub fn forward(&self) -> Vec3 {
        self.rotation.normalize() * Vec3::NEG_Z
    }

    /// The camera's right axis.
    #[must_use]
    pub fn right(&self) -> Vec3 {
        self.rotation.normalize() * Vec3::X
    }

    /// The camera's up axis.
    #[must_use]
    pub fn up(&self) -> Vec3 {
        self.rotation.normalize() * Vec3::Y
    }

    /// World to view space.
    #[must_use]
    pub fn view_matrix(&self) -> Mat4 {
        Mat4::from_rotation_translation(self.rotation.normalize(), self.position).inverse()
    }

    /// View to clip space: right-handed perspective with `0..1` depth (FR-6.1). Out-of-range
    /// settings are clamped so the matrix is always finite.
    #[must_use]
    pub fn projection_matrix(&self) -> Mat4 {
        let fov = self.fov_y.clamp(1e-3, std::f32::consts::PI - 1e-3);
        let near = self.near.max(1e-5);
        let far = self.far.max(near * 1.001);
        glam::camera::rh::proj::directx::perspective(fov, self.aspect_ratio(), near, far)
    }

    /// World to clip space.
    #[must_use]
    pub fn view_projection_matrix(&self) -> Mat4 {
        self.projection_matrix() * self.view_matrix()
    }

    /// The six planes bounding what the camera sees.
    #[must_use]
    pub fn frustum(&self) -> Frustum {
        Frustum::from_view_projection(&self.view_projection_matrix())
    }

    /// The world-space ray through a window position in physical pixels (origin top-left),
    /// such as the cursor: its origin on the near plane and its unit direction.
    #[must_use]
    pub fn screen_ray(&self, screen: Vec2) -> (Vec3, Vec3) {
        let ndc = Vec2::new(
            2.0 * screen.x / self.viewport.x.max(1.0) - 1.0,
            1.0 - 2.0 * screen.y / self.viewport.y.max(1.0),
        );
        let inverse = self.view_projection_matrix().inverse();
        let near = inverse.project_point3(ndc.extend(0.0));
        let far = inverse.project_point3(ndc.extend(1.0));
        (near, (far - near).normalize_or_zero())
    }

    /// Projects a world position to window pixels (origin top-left). `None` if it is behind
    /// the camera.
    #[must_use]
    pub fn world_to_screen(&self, world: Vec3) -> Option<Vec2> {
        let clip = self.view_projection_matrix() * world.extend(1.0);
        if clip.w <= 0.0 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some(Vec2::new(
            f32::midpoint(ndc.x, 1.0) * self.viewport.x,
            (1.0 - ndc.y) * 0.5 * self.viewport.y,
        ))
    }
}

/// GPU uniform for the 3D camera.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Camera3DUniform {
    /// World to clip space.
    pub view_proj: [[f32; 4]; 4],
    /// The eye position in `xyz`; `w` is 1.
    pub position: [f32; 4],
}

impl Camera3DUniform {
    /// The uniform for `camera`.
    #[must_use]
    pub fn new(camera: &Camera3D) -> Self {
        Self {
            view_proj: camera.view_projection_matrix().to_cols_array_2d(),
            position: camera.position.extend(1.0).to_array(),
        }
    }
}

/// The six planes of a view frustum, each `(normal, d)` with the normal pointing inwards:
/// a point `p` is inside a plane when `normal · p + d ≥ 0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frustum {
    /// Left, right, bottom, top, near, far.
    pub planes: [Vec4; 6],
}

impl Frustum {
    /// Extracts the planes from a world-to-clip matrix with `0..1` depth (the
    /// Gribb–Hartmann method).
    #[must_use]
    pub fn from_view_projection(m: &Mat4) -> Self {
        let row = |i| m.row(i);
        let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
        let planes = [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2].map(|p| {
            let len = p.truncate().length();
            if len > 0.0 { p / len } else { p }
        });
        Self { planes }
    }

    /// Whether any part of `sphere` may be visible: `false` only if it lies entirely
    /// outside one of the planes (FR-6.5).
    #[must_use]
    pub fn intersects_sphere(&self, sphere: &BoundingSphere) -> bool {
        self.planes
            .iter()
            .all(|plane| plane.truncate().dot(sphere.center) + plane.w >= -sphere.radius)
    }
}

/// Orbits a camera around a target point: drag to rotate, scroll to zoom, and pan to move
/// the target (FR-6.1).
#[derive(Debug, Clone, PartialEq)]
pub struct OrbitController {
    /// The point the camera looks at.
    pub target: Vec3,
    /// Distance from the target.
    pub distance: f32,
    /// Rotation about +Y in radians; 0 puts the camera on the +Z side of the target.
    pub yaw: f32,
    /// Elevation in radians; positive looks down on the target from above.
    pub pitch: f32,
    /// The closest the camera may come.
    pub min_distance: f32,
    /// The farthest the camera may go.
    pub max_distance: f32,
    /// Radians turned per pixel dragged.
    pub rotate_speed: f32,
    /// Fraction of the distance moved per scroll line.
    pub zoom_speed: f32,
}

impl Default for OrbitController {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            distance: 8.0,
            yaw: 0.0,
            pitch: 0.4,
            min_distance: 0.5,
            max_distance: 200.0,
            rotate_speed: 0.008,
            zoom_speed: 0.1,
        }
    }
}

/// The pitch limit, just short of straight up or down so the view never flips.
const MAX_PITCH: f32 = std::f32::consts::FRAC_PI_2 - 0.01;

impl OrbitController {
    /// Rotates by a mouse movement in pixels: right turns the camera to the right around
    /// the target, down raises it.
    pub fn rotate(&mut self, delta: Vec2) {
        self.yaw -= delta.x * self.rotate_speed;
        self.pitch = (self.pitch + delta.y * self.rotate_speed).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Zooms by scroll lines: positive moves closer.
    pub fn zoom(&mut self, lines: f32) {
        let factor = (1.0 - self.zoom_speed).powf(lines);
        self.distance = (self.distance * factor).clamp(self.min_distance, self.max_distance);
    }

    /// Moves the target by a mouse movement in pixels, so the point under the cursor
    /// follows it, for a camera with `fov_y` and `viewport_height`.
    pub fn pan(&mut self, delta: Vec2, fov_y: f32, viewport_height: f32) {
        let world_per_pixel = 2.0 * self.distance * (fov_y * 0.5).tan() / viewport_height.max(1.0);
        let rotation = self.rotation();
        let right = rotation * Vec3::X;
        let up = rotation * Vec3::Y;
        self.target += (-right * delta.x + up * delta.y) * world_per_pixel;
    }

    fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(-self.pitch)
    }

    /// The eye position for the current settings.
    #[must_use]
    pub fn eye(&self) -> Vec3 {
        self.target + self.rotation() * Vec3::Z * self.distance.max(self.min_distance)
    }

    /// Places `camera` at [`OrbitController::eye`], looking at the target.
    pub fn apply(&self, camera: &mut Camera3D) {
        camera.position = self.eye();
        camera.rotation = self.rotation();
    }
}

/// First-person camera control: look around with the mouse and move along the camera's
/// own axes (FR-6.1).
#[derive(Debug, Clone, PartialEq)]
pub struct FlyController {
    /// Rotation about +Y in radians; 0 looks along −Z.
    pub yaw: f32,
    /// Elevation in radians; positive looks up.
    pub pitch: f32,
    /// Units per second.
    pub speed: f32,
    /// Radians turned per pixel the mouse moves.
    pub sensitivity: f32,
}

impl Default for FlyController {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            speed: 5.0,
            sensitivity: 0.003,
        }
    }
}

impl FlyController {
    /// A controller that keeps `camera`'s current heading.
    #[must_use]
    pub fn from_camera(camera: &Camera3D) -> Self {
        let forward = camera.forward();
        Self {
            yaw: (-forward.x).atan2(-forward.z),
            pitch: forward.y.clamp(-1.0, 1.0).asin(),
            ..Self::default()
        }
    }

    /// Turns by a mouse movement in pixels: right turns right, down looks down.
    pub fn look(&mut self, delta: Vec2) {
        self.yaw -= delta.x * self.sensitivity;
        self.pitch = (self.pitch - delta.y * self.sensitivity).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Applies the heading to `camera` and moves it by `direction` (x right, y up, z
    /// forward, each in `-1..=1`) for `dt` seconds. Up and down follow the world's +Y so the
    /// camera does not climb when looking up and strafing.
    pub fn update(&self, camera: &mut Camera3D, direction: Vec3, dt: f32) {
        camera.rotation = Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch);
        let movement =
            camera.right() * direction.x + Vec3::Y * direction.y + camera.forward() * direction.z;
        camera.position += movement.clamp_length_max(1.0) * self.speed * dt;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    fn camera() -> Camera3D {
        let mut camera = Camera3D::looking_at(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO);
        camera.resize(800, 600);
        camera
    }

    #[test]
    fn projection_maps_near_and_far_to_zero_and_one() {
        let camera = camera();
        let vp = camera.view_projection_matrix();
        let near = vp.project_point3(Vec3::new(0.0, 0.0, 10.0 - camera.near));
        let far = vp.project_point3(Vec3::new(0.0, 0.0, 10.0 - camera.far));
        assert!(near.z.abs() < 1e-4, "{near}");
        assert!((far.z - 1.0).abs() < 1e-4, "{far}");
        // Right-handed, Y up: +X is right of centre, +Y above.
        let p = vp.project_point3(Vec3::new(1.0, 1.0, 0.0));
        assert!(p.x > 0.0 && p.y > 0.0);
        // The vertical FOV spans exactly the clip range at the target's distance.
        let top = 10.0 * (camera.fov_y * 0.5).tan();
        assert!((vp.project_point3(Vec3::new(0.0, top, 0.0)).y - 1.0).abs() < 1e-4);
        // A degenerate setup still gives a finite matrix.
        let broken = Camera3D {
            fov_y: 0.0,
            near: 0.0,
            far: -1.0,
            ..camera
        };
        assert!(broken.projection_matrix().is_finite());
    }

    #[test]
    fn screen_conversions_invert_each_other() {
        let camera = camera();
        let centre = camera.world_to_screen(Vec3::ZERO).unwrap();
        assert!(close(centre.extend(0.0), Vec3::new(400.0, 300.0, 0.0)));
        let point = Vec3::new(1.5, -0.5, 2.0);
        let screen = camera.world_to_screen(point).unwrap();
        let (origin, dir) = camera.screen_ray(screen);
        // The point lies on the ray.
        let t = (point - origin).dot(dir);
        assert!(close(origin + dir * t, point));
        assert_eq!(camera.world_to_screen(Vec3::new(0.0, 0.0, 20.0)), None);
    }

    #[test]
    fn frustum_culls_spheres_outside_any_plane() {
        let frustum = camera().frustum();
        let sphere = |x, y, z, radius| BoundingSphere {
            center: Vec3::new(x, y, z),
            radius,
        };
        assert!(frustum.intersects_sphere(&sphere(0.0, 0.0, 0.0, 1.0)));
        // Behind the camera, past the far plane, or far to the side.
        assert!(!frustum.intersects_sphere(&sphere(0.0, 0.0, 12.0, 1.0)));
        assert!(!frustum.intersects_sphere(&sphere(0.0, 0.0, -2000.0, 1.0)));
        assert!(!frustum.intersects_sphere(&sphere(100.0, 0.0, 0.0, 1.0)));
        assert!(!frustum.intersects_sphere(&sphere(0.0, -100.0, 0.0, 1.0)));
        // Just outside the left edge, but large enough to reach in.
        let half_width = 10.0 * (camera().fov_y * 0.5).tan() * camera().aspect_ratio();
        assert!(!frustum.intersects_sphere(&sphere(-half_width - 1.0, 0.0, 0.0, 0.5)));
        assert!(frustum.intersects_sphere(&sphere(-half_width - 1.0, 0.0, 0.0, 2.0)));
        for plane in frustum.planes {
            assert!((plane.truncate().length() - 1.0).abs() < 1e-4);
        }
    }

    #[test]
    fn orbit_controller_circles_the_target() {
        let mut orbit = OrbitController {
            target: Vec3::new(1.0, 0.0, 0.0),
            distance: 4.0,
            pitch: 0.0,
            ..OrbitController::default()
        };
        let mut camera = camera();
        orbit.apply(&mut camera);
        assert!(close(camera.position, Vec3::new(1.0, 0.0, 4.0)));
        assert!(close(camera.forward(), Vec3::NEG_Z));

        // Dragging right moves the eye to the right of where it was looking from.
        orbit.rotate(Vec2::new(
            std::f32::consts::FRAC_PI_2 / orbit.rotate_speed,
            0.0,
        ));
        orbit.apply(&mut camera);
        assert!(
            close(camera.position, Vec3::new(-3.0, 0.0, 0.0)),
            "{}",
            camera.position
        );
        assert!(close(camera.forward(), Vec3::X));

        // Dragging down raises the eye; pitch stops short of the pole.
        orbit.rotate(Vec2::new(0.0, 10_000.0));
        orbit.apply(&mut camera);
        assert!(camera.position.y > 3.9 && camera.position.y < 4.0);
        assert!((camera.position - orbit.target).length() - 4.0 < 1e-4);
        assert!(camera.forward().y < -0.99);

        orbit.zoom(1000.0);
        assert!((orbit.distance - orbit.min_distance).abs() < 1e-6);
        orbit.zoom(-1000.0);
        assert!((orbit.distance - orbit.max_distance).abs() < 1e-3);
    }

    #[test]
    fn orbit_pan_moves_the_target_with_the_cursor() {
        let mut orbit = OrbitController {
            distance: 10.0,
            pitch: 0.0,
            ..OrbitController::default()
        };
        let mut camera = camera();
        orbit.apply(&mut camera);
        let before = camera.world_to_screen(Vec3::ZERO).unwrap();
        orbit.pan(Vec2::new(50.0, -20.0), camera.fov_y, camera.viewport.y);
        orbit.apply(&mut camera);
        // The world origin moved on screen exactly as far as the mouse did.
        let after = camera.world_to_screen(Vec3::ZERO).unwrap();
        assert!(close(
            (after - before).extend(0.0),
            Vec3::new(50.0, -20.0, 0.0)
        ));
    }

    #[test]
    fn fly_controller_moves_along_the_view() {
        let mut camera = camera();
        let mut fly = FlyController::from_camera(&camera);
        assert!(fly.yaw.abs() < 1e-6 && fly.pitch.abs() < 1e-6);
        fly.update(&mut camera, Vec3::new(0.0, 0.0, 1.0), 1.0);
        assert!(close(camera.position, Vec3::new(0.0, 0.0, 5.0)));

        // Turn right a quarter turn and strafe right: that is now +Z.
        fly.look(Vec2::new(
            std::f32::consts::FRAC_PI_2 / fly.sensitivity,
            0.0,
        ));
        fly.update(&mut camera, Vec3::new(1.0, 0.0, 0.0), 1.0);
        assert!(close(camera.forward(), Vec3::X));
        assert!(close(camera.position, Vec3::new(0.0, 0.0, 10.0)));

        // Diagonal movement is no faster than straight movement.
        let start = camera.position;
        fly.update(&mut camera, Vec3::new(1.0, 1.0, 1.0), 1.0);
        assert!(((camera.position - start).length() - fly.speed).abs() < 1e-4);

        // Looking down then round-tripping through from_camera keeps the heading.
        fly.look(Vec2::new(0.0, 200.0));
        fly.update(&mut camera, Vec3::ZERO, 0.0);
        let again = FlyController::from_camera(&camera);
        assert!((again.yaw - fly.yaw).abs() < 1e-4 && (again.pitch - fly.pitch).abs() < 1e-4);
        assert!(camera.forward().y < 0.0);
    }
}
