//! The solver: broad phase, narrow phase, sequential impulses, events and raycasts.

use crate::body::{BodyType, RigidBody};
use crate::collider::{Aabb, Collider, Shape};
use crate::contact::{Contact, contact_within};
use strata_core::math::Vec2;
use strata_ecs::{Entity, Events};

/// Global simulation parameters.
///
/// The defaults are tuned for worlds measured in pixels, as in the engine's examples
/// (gravity of 980 units/s² is about 1 g at 100 pixels per metre).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicsSettings {
    /// Acceleration applied to dynamic bodies, scaled by their `gravity_scale`.
    pub gravity: Vec2,
    /// Seconds per physics step. Must match the fixed timestep the step runs in.
    pub timestep: f32,
    /// Sequential impulse iterations per step (FR-4.3). More is stiffer and slower.
    pub solver_iterations: u32,
    /// Closing speed below which contacts do not bounce, so resting bodies settle. Must be
    /// well above `gravity * timestep`, or a resting body keeps hopping.
    pub restitution_threshold: f32,
    /// Penetration allowed without positional correction, which avoids jitter.
    pub position_slop: f32,
    /// Fraction of the remaining penetration removed each step, in `[0, 1]`.
    pub position_correction: f32,
    /// Extra distance, beyond what bodies can travel in one step, at which contacts are
    /// created early ("speculative contacts"), so fast bodies stop at surfaces instead of
    /// sinking into them.
    pub contact_margin: f32,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        Self::new(1.0 / 60.0)
    }
}

impl PhysicsSettings {
    /// Default settings for the given step length in seconds.
    #[must_use]
    pub const fn new(timestep: f32) -> Self {
        Self {
            gravity: Vec2::new(0.0, -980.0),
            timestep,
            solver_iterations: 8,
            restitution_threshold: 100.0,
            position_slop: 0.5,
            position_correction: 0.4,
            contact_margin: 2.0,
        }
    }

    /// Returns `self` with `gravity` set.
    #[must_use]
    pub const fn with_gravity(mut self, gravity: Vec2) -> Self {
        self.gravity = gravity;
        self
    }
}

/// The stage of a contact between two colliders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollisionPhase {
    /// The colliders started touching this step.
    Started,
    /// The colliders were already touching and still are.
    Persisting,
    /// The colliders stopped touching this step (or one of them was removed).
    Ended,
}

/// A contact between two colliders, sent to [`Events<CollisionEvent>`] by
/// [`physics_step`](crate::physics_step) (FR-4.3).
///
/// Events of one step are ordered by `(a, b)`, and `a < b`, so the order is deterministic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollisionEvent {
    /// Started, persisting or ended.
    pub phase: CollisionPhase,
    /// The entity with the lower id.
    pub a: Entity,
    /// The entity with the higher id.
    pub b: Entity,
    /// Unit contact normal from `a` towards `b`. Zero for [`CollisionPhase::Ended`].
    pub normal: Vec2,
    /// Contact point. Zero for [`CollisionPhase::Ended`].
    pub point: Vec2,
    /// Penetration depth before correction. Zero for [`CollisionPhase::Ended`].
    pub depth: f32,
    /// Normal impulse the solver applied (mass × speed change). Useful for sound volume.
    pub impulse: f32,
    /// Whether either collider is a sensor (no impulses were applied).
    pub sensor: bool,
}

impl CollisionEvent {
    /// Whether `entity` is one of the two colliders.
    #[must_use]
    pub fn involves(&self, entity: Entity) -> bool {
        self.a == entity || self.b == entity
    }

    /// The other entity, if `entity` is one of the two.
    #[must_use]
    pub fn other(&self, entity: Entity) -> Option<Entity> {
        if self.a == entity {
            Some(self.b)
        } else if self.b == entity {
            Some(self.a)
        } else {
            None
        }
    }
}

/// The closest hit of [`PhysicsWorld::raycast`] (FR-4.4).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    /// The collider's entity.
    pub entity: Entity,
    /// World-space hit point.
    pub point: Vec2,
    /// Surface normal at the hit, facing the ray. `-direction` when the ray starts inside.
    pub normal: Vec2,
    /// Distance from the origin (`0` when the ray starts inside).
    pub distance: f32,
}

/// One body as the solver sees it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BodyState {
    pub entity: Entity,
    pub position: Vec2,
    pub body: RigidBody,
    pub collider: Option<Collider>,
}

#[derive(Debug, Clone, Copy)]
struct Proxy {
    entity: Entity,
    index: usize,
    aabb: Aabb,
}

#[derive(Debug, Clone, Copy)]
struct Manifold {
    a: usize,
    b: usize,
    pair: (Entity, Entity),
    contact: Contact,
    restitution: f32,
    friction: f32,
    sensor: bool,
    /// Relative normal velocity at the start of the step (before gravity), for restitution.
    closing_velocity: f32,
    velocity_bias: f32,
    normal_impulse: f32,
    tangent_impulse: f32,
}

#[derive(Debug, Clone, Copy)]
struct ColliderSnapshot {
    entity: Entity,
    position: Vec2,
    collider: Collider,
}

/// Solver state, kept as a resource between steps: contact history for
/// [`CollisionPhase`] tracking, collider positions for raycasts, and scratch buffers that are
/// reused so steady-state steps do not allocate (NFR-5.3).
#[derive(Debug, Default)]
pub struct PhysicsWorld {
    pub(crate) bodies: Vec<BodyState>,
    proxies: Vec<Proxy>,
    pairs: Vec<(usize, usize)>,
    manifolds: Vec<Manifold>,
    /// Touching pairs of the previous step, sorted.
    touching: Vec<(Entity, Entity)>,
    /// Touching pairs of this step with their manifold index, sorted.
    touching_next: Vec<((Entity, Entity), usize)>,
    snapshot: Vec<ColliderSnapshot>,
}

impl PhysicsWorld {
    /// Creates an empty physics world.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of colliders as of the last step.
    #[must_use]
    pub fn collider_count(&self) -> usize {
        self.snapshot.len()
    }

    /// Number of touching collider pairs as of the last step.
    #[must_use]
    pub fn contact_count(&self) -> usize {
        self.touching.len()
    }

    /// Casts a ray and returns the closest non-sensor collider it hits within
    /// `max_distance`, among colliders whose `layers` intersect `layer_mask` (FR-4.4).
    ///
    /// Uses collider positions from the end of the last physics step. Returns `None` for a
    /// zero or non-finite `direction`. Ties go to the lower entity id.
    #[must_use]
    pub fn raycast(
        &self,
        origin: Vec2,
        direction: Vec2,
        max_distance: f32,
        layer_mask: u32,
    ) -> Option<RayHit> {
        let length = direction.length();
        if !(length.is_finite() && length > 0.0) {
            return None;
        }
        let dir = direction / length;
        let mut best: Option<RayHit> = None;
        for s in &self.snapshot {
            if s.collider.sensor || s.collider.layers & layer_mask == 0 {
                continue;
            }
            let Some((distance, normal)) = ray_shape(origin, dir, &s.collider.shape, s.position)
            else {
                continue;
            };
            if distance <= max_distance && best.is_none_or(|b| distance < b.distance) {
                best = Some(RayHit {
                    entity: s.entity,
                    point: origin + dir * distance,
                    normal,
                    distance,
                });
            }
        }
        best
    }

    /// Advances the bodies in `self.bodies` by one step and sends collision events.
    pub(crate) fn step(&mut self, settings: &PhysicsSettings, events: &mut Events<CollisionEvent>) {
        self.broad_phase(settings);
        self.narrow_phase(settings);
        self.integrate_forces(settings);
        self.solve_velocities(settings);
        self.integrate_positions(settings.timestep);
        self.correct_positions(settings);
        self.send_events(settings, events);
        self.take_snapshot();
    }

    /// Sweep and prune on the x axis (FR-4.2). Output pairs are sorted by `(Entity, Entity)`.
    ///
    /// Boxes are grown by how far each body can move this step plus half the contact margin,
    /// so every pair the narrow phase may treat speculatively is found.
    fn broad_phase(&mut self, settings: &PhysicsSettings) {
        let Self {
            bodies,
            proxies,
            pairs,
            ..
        } = self;
        proxies.clear();
        for (index, body) in bodies.iter().enumerate() {
            if let Some(collider) = &body.collider {
                let mut aabb = collider.shape.aabb(body.position);
                let grow = Vec2::splat(sweep(body, settings) + settings.contact_margin * 0.5);
                aabb.min -= grow;
                aabb.max += grow;
                proxies.push(Proxy {
                    entity: body.entity,
                    index,
                    aabb,
                });
            }
        }
        proxies.sort_unstable_by(|p, q| {
            p.aabb
                .min
                .x
                .total_cmp(&q.aabb.min.x)
                .then(p.entity.cmp(&q.entity))
        });

        pairs.clear();
        for (i, p) in proxies.iter().enumerate() {
            for q in &proxies[i + 1..] {
                if q.aabb.min.x > p.aabb.max.x {
                    break;
                }
                if !p.aabb.overlaps(&q.aabb) {
                    continue;
                }
                let (a, b) = (&bodies[p.index], &bodies[q.index]);
                if a.body.body_type == BodyType::Static && b.body.body_type == BodyType::Static {
                    continue;
                }
                let (Some(ca), Some(cb)) = (&a.collider, &b.collider) else {
                    continue;
                };
                if !ca.interacts_with(cb) {
                    continue;
                }
                pairs.push(if p.entity < q.entity {
                    (p.index, q.index)
                } else {
                    (q.index, p.index)
                });
            }
        }
        pairs.sort_unstable_by_key(|&(a, b)| (bodies[a].entity, bodies[b].entity));
    }

    fn narrow_phase(&mut self, settings: &PhysicsSettings) {
        self.manifolds.clear();
        for &(ia, ib) in &self.pairs {
            let (a, b) = (&self.bodies[ia], &self.bodies[ib]);
            let (Some(ca), Some(cb)) = (&a.collider, &b.collider) else {
                continue;
            };
            // Sensors only report real overlaps; solid pairs look ahead one step.
            let margin = if ca.sensor || cb.sensor {
                0.0
            } else {
                sweep(a, settings) + sweep(b, settings) + settings.contact_margin
            };
            let found = contact_within(&ca.shape, a.position, &cb.shape, b.position, margin);
            if let Some(contact) = found {
                let closing_velocity = (b.body.velocity - a.body.velocity).dot(contact.normal);
                self.manifolds.push(Manifold {
                    a: ia,
                    b: ib,
                    pair: (a.entity, b.entity),
                    contact,
                    restitution: ca.restitution.max(cb.restitution),
                    friction: (ca.friction * cb.friction).sqrt(),
                    sensor: ca.sensor || cb.sensor,
                    closing_velocity,
                    velocity_bias: 0.0,
                    normal_impulse: 0.0,
                    tangent_impulse: 0.0,
                });
            }
        }
    }

    /// Semi-implicit Euler, part 1: velocities from gravity, acceleration and damping.
    fn integrate_forces(&mut self, settings: &PhysicsSettings) {
        let dt = settings.timestep;
        for state in &mut self.bodies {
            let body = &mut state.body;
            if body.body_type != BodyType::Dynamic {
                continue;
            }
            body.velocity += (settings.gravity * body.gravity_scale + body.acceleration) * dt;
            body.velocity *= 1.0 / (1.0 + dt * body.linear_damping.max(0.0));
        }
    }

    /// Sequential impulses with accumulated clamping (FR-4.3), then a restitution pass.
    ///
    /// A separated (speculative) contact may close at most its gap this step; touching
    /// contacts may not close at all. Penetration is left to [`Self::correct_positions`].
    fn solve_velocities(&mut self, settings: &PhysicsSettings) {
        let Self {
            bodies, manifolds, ..
        } = self;
        let dt = settings.timestep;
        for m in manifolds.iter_mut() {
            m.velocity_bias = if dt > 0.0 {
                m.contact.depth.min(0.0) / dt
            } else {
                0.0
            };
        }
        for _ in 0..settings.solver_iterations {
            for m in manifolds.iter_mut() {
                if m.sensor {
                    continue;
                }
                let (ima, imb) = (bodies[m.a].body.inv_mass(), bodies[m.b].body.inv_mass());
                let k = ima + imb;
                if k <= 0.0 {
                    continue;
                }
                let n = m.contact.normal;
                let mut va = bodies[m.a].body.velocity;
                let mut vb = bodies[m.b].body.velocity;

                // Normal: push apart, never pull together.
                let vn = (vb - va).dot(n);
                let lambda = (m.velocity_bias - vn) / k;
                let total = (m.normal_impulse + lambda).max(0.0);
                let applied = total - m.normal_impulse;
                m.normal_impulse = total;
                va -= n * (applied * ima);
                vb += n * (applied * imb);

                // Friction along the tangent, bounded by the normal impulse.
                let t = n.perp();
                let vt = (vb - va).dot(t);
                let limit = m.friction * m.normal_impulse;
                let total_t = (m.tangent_impulse - vt / k).clamp(-limit, limit);
                let applied_t = total_t - m.tangent_impulse;
                m.tangent_impulse = total_t;
                va -= t * (applied_t * ima);
                vb += t * (applied_t * imb);

                bodies[m.a].body.velocity = va;
                bodies[m.b].body.velocity = vb;
            }
        }

        // Bounce contacts that were closing fast and received an impulse.
        for m in manifolds.iter_mut() {
            if m.sensor
                || m.restitution <= 0.0
                || m.normal_impulse <= 0.0
                || -m.closing_velocity <= settings.restitution_threshold
            {
                continue;
            }
            let (ima, imb) = (bodies[m.a].body.inv_mass(), bodies[m.b].body.inv_mass());
            let k = ima + imb;
            if k <= 0.0 {
                continue;
            }
            let n = m.contact.normal;
            let vn = (bodies[m.b].body.velocity - bodies[m.a].body.velocity).dot(n);
            let lambda = -(vn + m.restitution * m.closing_velocity) / k;
            let total = (m.normal_impulse + lambda).max(0.0);
            let applied = total - m.normal_impulse;
            m.normal_impulse = total;
            bodies[m.a].body.velocity -= n * (applied * ima);
            bodies[m.b].body.velocity += n * (applied * imb);
        }
    }

    /// Semi-implicit Euler, part 2: positions from the new velocities.
    fn integrate_positions(&mut self, dt: f32) {
        for state in &mut self.bodies {
            if state.body.body_type != BodyType::Static {
                state.position += state.body.velocity * dt;
            }
        }
    }

    /// Removes part of the remaining penetration so stacks do not sink.
    fn correct_positions(&mut self, settings: &PhysicsSettings) {
        for m in &self.manifolds {
            if m.sensor {
                continue;
            }
            let (ima, imb) = (
                self.bodies[m.a].body.inv_mass(),
                self.bodies[m.b].body.inv_mass(),
            );
            let k = ima + imb;
            if k <= 0.0 {
                continue;
            }
            let depth = (m.contact.depth - settings.position_slop).max(0.0);
            let correction = m.contact.normal * (depth / k * settings.position_correction);
            self.bodies[m.a].position -= correction * ima;
            self.bodies[m.b].position += correction * imb;
        }
    }

    /// Diffs this step's touching contacts against the previous step's (both sorted by pair).
    ///
    /// A solid contact touches when the solver pushed on it or the gap is within
    /// `position_slop`; a sensor contact touches when the shapes overlap.
    fn send_events(&mut self, settings: &PhysicsSettings, events: &mut Events<CollisionEvent>) {
        self.touching_next.clear();
        for (index, m) in self.manifolds.iter().enumerate() {
            let touching = if m.sensor {
                m.contact.depth > 0.0
            } else {
                m.normal_impulse > 0.0 || m.contact.depth >= -settings.position_slop
            };
            if touching {
                self.touching_next.push((m.pair, index));
            }
        }

        let ended = |pair: (Entity, Entity)| CollisionEvent {
            phase: CollisionPhase::Ended,
            a: pair.0,
            b: pair.1,
            normal: Vec2::ZERO,
            point: Vec2::ZERO,
            depth: 0.0,
            impulse: 0.0,
            sensor: false,
        };
        let touching = |m: &Manifold, phase| CollisionEvent {
            phase,
            a: m.pair.0,
            b: m.pair.1,
            normal: m.contact.normal,
            point: m.contact.point,
            depth: m.contact.depth.max(0.0),
            impulse: m.normal_impulse,
            sensor: m.sensor,
        };

        let (mut i, mut j) = (0, 0);
        loop {
            match (self.touching.get(i), self.touching_next.get(j)) {
                (Some(&previous), Some(&(pair, index))) if previous == pair => {
                    events.send(touching(&self.manifolds[index], CollisionPhase::Persisting));
                    i += 1;
                    j += 1;
                }
                (Some(&previous), Some(&(pair, _))) if previous < pair => {
                    events.send(ended(previous));
                    i += 1;
                }
                (Some(&previous), None) => {
                    events.send(ended(previous));
                    i += 1;
                }
                (_, Some(&(_, index))) => {
                    events.send(touching(&self.manifolds[index], CollisionPhase::Started));
                    j += 1;
                }
                (None, None) => break,
            }
        }

        self.touching.clear();
        self.touching
            .extend(self.touching_next.iter().map(|&(pair, _)| pair));
    }

    fn take_snapshot(&mut self) {
        self.snapshot.clear();
        for state in &self.bodies {
            if let Some(collider) = state.collider {
                self.snapshot.push(ColliderSnapshot {
                    entity: state.entity,
                    position: state.position,
                    collider,
                });
            }
        }
        self.snapshot.sort_unstable_by_key(|s| s.entity);
    }
}

/// How far a body can move in one step at its current speed.
fn sweep(state: &BodyState, settings: &PhysicsSettings) -> f32 {
    if state.body.body_type == BodyType::Static {
        0.0
    } else {
        state.body.velocity.length() * settings.timestep
    }
}

/// Distance and normal where a ray (unit `dir`) first hits `shape` at `center`.
fn ray_shape(origin: Vec2, dir: Vec2, shape: &Shape, center: Vec2) -> Option<(f32, Vec2)> {
    match *shape {
        Shape::Circle { radius } => {
            let m = origin - center;
            let c = m.length_squared() - radius * radius;
            if c <= 0.0 {
                return Some((0.0, -dir));
            }
            let b = m.dot(dir);
            if b > 0.0 {
                return None;
            }
            let discriminant = b * b - c;
            if discriminant < 0.0 {
                return None;
            }
            let t = -b - discriminant.sqrt();
            let normal = (origin + dir * t - center).normalize_or(-dir);
            Some((t, normal))
        }
        Shape::Box { half_extents } => {
            let aabb = Aabb::from_center(center, half_extents);
            if aabb.contains(origin) {
                return Some((0.0, -dir));
            }
            let mut t_min = f32::NEG_INFINITY;
            let mut t_max = f32::INFINITY;
            let mut normal = Vec2::ZERO;
            for (axis, unit) in [(0, Vec2::X), (1, Vec2::Y)] {
                let (o, d, lo, hi) = (origin[axis], dir[axis], aabb.min[axis], aabb.max[axis]);
                if d.abs() <= f32::EPSILON {
                    if o < lo || o > hi {
                        return None;
                    }
                    continue;
                }
                let (t1, t2) = ((lo - o) / d, (hi - o) / d);
                let (near, far, face) = if t1 < t2 {
                    (t1, t2, -unit)
                } else {
                    (t2, t1, unit)
                };
                if near > t_min {
                    t_min = near;
                    normal = face;
                }
                t_max = t_max.min(far);
                if t_min > t_max {
                    return None;
                }
            }
            (t_min >= 0.0).then_some((t_min, normal))
        }
    }
}
