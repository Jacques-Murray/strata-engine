//! Narrow phase: contact generation between pairs of shapes (FR-4.3).

use crate::collider::Shape;
use strata_core::math::Vec2;

/// Where and how deeply two shapes overlap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    /// Unit normal pointing from the first shape towards the second.
    pub normal: Vec2,
    /// Penetration depth along `normal` (positive when overlapping).
    pub depth: f32,
    /// A representative contact point in world space.
    pub point: Vec2,
}

/// Tests `a` at `pa` against `b` at `pb`. Returns `None` when they do not overlap.
#[must_use]
pub fn contact(a: &Shape, pa: Vec2, b: &Shape, pb: Vec2) -> Option<Contact> {
    contact_within(a, pa, b, pb, 0.0).filter(|c| c.depth > 0.0)
}

/// Like [`contact`], but also returns pairs separated by less than `margin`, with a negative
/// `depth` (the separation, as a lower bound). Used for speculative contacts.
pub(crate) fn contact_within(
    a: &Shape,
    pa: Vec2,
    b: &Shape,
    pb: Vec2,
    margin: f32,
) -> Option<Contact> {
    match (*a, *b) {
        (Shape::Circle { radius: ra }, Shape::Circle { radius: rb }) => {
            circle_circle(pa, ra, pb, rb, margin)
        }
        (Shape::Box { half_extents: ha }, Shape::Box { half_extents: hb }) => {
            box_box(pa, ha, pb, hb, margin)
        }
        (Shape::Circle { radius }, Shape::Box { half_extents }) => {
            circle_box(pa, radius, pb, half_extents, margin)
        }
        (Shape::Box { half_extents }, Shape::Circle { radius }) => {
            circle_box(pb, radius, pa, half_extents, margin).map(|c| Contact {
                normal: -c.normal,
                ..c
            })
        }
    }
}

fn circle_circle(pa: Vec2, ra: f32, pb: Vec2, rb: f32, margin: f32) -> Option<Contact> {
    let d = pb - pa;
    let radii = ra + rb;
    let dist_sq = d.length_squared();
    let reach = radii + margin;
    if dist_sq >= reach * reach {
        return None;
    }
    let dist = dist_sq.sqrt();
    // Coincident centres: pick a fixed direction so the result stays deterministic.
    let normal = if dist > f32::EPSILON {
        d / dist
    } else {
        Vec2::Y
    };
    Some(Contact {
        normal,
        depth: radii - dist,
        point: pa + normal * ra,
    })
}

fn box_box(pa: Vec2, ha: Vec2, pb: Vec2, hb: Vec2, margin: f32) -> Option<Contact> {
    let d = pb - pa;
    let overlap = ha + hb - d.abs();
    if overlap.x <= -margin || overlap.y <= -margin {
        return None;
    }
    // Separating-axis test: the axis of least overlap. When separated, its (negative)
    // overlap is a lower bound on the true distance.
    let (normal, depth) = if overlap.x < overlap.y {
        (Vec2::new(sign(d.x), 0.0), overlap.x)
    } else {
        (Vec2::new(0.0, sign(d.y)), overlap.y)
    };
    // Centre of the overlapping region (or of the gap, when separated).
    let min = (pa - ha).max(pb - hb);
    let max = (pa + ha).min(pb + hb);
    Some(Contact {
        normal,
        depth,
        point: (min + max) * 0.5,
    })
}

/// Circle at `c` (radius `r`) against a box at `pb` (half extents `h`); the normal points from
/// the circle to the box.
fn circle_box(c: Vec2, r: f32, pb: Vec2, h: Vec2, margin: f32) -> Option<Contact> {
    let min = pb - h;
    let max = pb + h;
    let closest = c.clamp(min, max);
    if closest == c {
        // Centre inside the box: push out through the nearest face.
        let faces = [
            (c.x - min.x, Vec2::NEG_X),
            (max.x - c.x, Vec2::X),
            (c.y - min.y, Vec2::NEG_Y),
            (max.y - c.y, Vec2::Y),
        ];
        let (dist, outward) = faces
            .into_iter()
            .fold(faces[0], |best, f| if f.0 < best.0 { f } else { best });
        return Some(Contact {
            normal: -outward,
            depth: r + dist,
            point: c,
        });
    }
    let d = c - closest;
    let dist_sq = d.length_squared();
    let reach = r + margin;
    if dist_sq >= reach * reach {
        return None;
    }
    let dist = dist_sq.sqrt();
    Some(Contact {
        normal: -d / dist,
        depth: r - dist,
        point: closest,
    })
}

/// `1.0` for zero, so touching centres still get a direction.
fn sign(v: f32) -> f32 {
    if v < 0.0 { -1.0 } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-5;

    fn circle(radius: f32) -> Shape {
        Shape::Circle { radius }
    }

    fn rect(hx: f32, hy: f32) -> Shape {
        Shape::Box {
            half_extents: Vec2::new(hx, hy),
        }
    }

    #[test]
    fn circles() {
        let c = contact(&circle(1.0), Vec2::ZERO, &circle(1.0), Vec2::new(1.5, 0.0)).unwrap();
        assert!((c.normal - Vec2::X).length() < EPS);
        assert!((c.depth - 0.5).abs() < EPS);
        assert!((c.point - Vec2::X).length() < EPS);
        assert!(contact(&circle(1.0), Vec2::ZERO, &circle(1.0), Vec2::new(2.0, 0.0)).is_none());
        let same = contact(&circle(1.0), Vec2::ZERO, &circle(2.0), Vec2::ZERO).unwrap();
        assert_eq!(same.normal, Vec2::Y);
        assert!((same.depth - 3.0).abs() < EPS);
    }

    #[test]
    fn boxes_pick_the_shallowest_axis() {
        let c = contact(
            &rect(1.0, 1.0),
            Vec2::ZERO,
            &rect(1.0, 1.0),
            Vec2::new(0.5, 1.8),
        )
        .unwrap();
        assert_eq!(c.normal, Vec2::Y);
        assert!((c.depth - 0.2).abs() < EPS);
        assert!((c.point - Vec2::new(0.25, 0.9)).length() < EPS);
        let left = contact(
            &rect(1.0, 1.0),
            Vec2::ZERO,
            &rect(1.0, 1.0),
            Vec2::new(-1.9, 0.0),
        )
        .unwrap();
        assert_eq!(left.normal, Vec2::NEG_X);
        assert!(
            contact(
                &rect(1.0, 1.0),
                Vec2::ZERO,
                &rect(1.0, 1.0),
                Vec2::new(2.0, 0.0)
            )
            .is_none()
        );
    }

    #[test]
    fn circle_against_box() {
        // Circle resting on top of a box: normal from circle down into the box.
        let c = contact(
            &circle(1.0),
            Vec2::new(0.0, 1.5),
            &rect(2.0, 1.0),
            Vec2::ZERO,
        )
        .unwrap();
        assert!((c.normal - Vec2::NEG_Y).length() < EPS);
        assert!((c.depth - 0.5).abs() < EPS);
        assert!((c.point - Vec2::new(0.0, 1.0)).length() < EPS);

        // Same pair with the order swapped flips the normal.
        let flipped = contact(
            &rect(2.0, 1.0),
            Vec2::ZERO,
            &circle(1.0),
            Vec2::new(0.0, 1.5),
        )
        .unwrap();
        assert!((flipped.normal - Vec2::Y).length() < EPS);

        // Corner: diagonal normal.
        let corner = contact(
            &circle(1.0),
            Vec2::new(2.5, 1.5),
            &rect(2.0, 1.0),
            Vec2::ZERO,
        )
        .unwrap();
        let expected = -Vec2::new(0.5, 0.5).normalize();
        assert!((corner.normal - expected).length() < EPS);

        // Centre inside the box, nearest face is the right one.
        let inside = contact(
            &circle(0.5),
            Vec2::new(1.8, 0.0),
            &rect(2.0, 1.0),
            Vec2::ZERO,
        )
        .unwrap();
        assert_eq!(inside.normal, Vec2::NEG_X);
        assert!((inside.depth - 0.7).abs() < EPS);

        assert!(
            contact(
                &circle(1.0),
                Vec2::new(0.0, 2.0),
                &rect(2.0, 1.0),
                Vec2::ZERO
            )
            .is_none()
        );
    }

    #[test]
    fn speculative_contacts_report_separation() {
        let c = contact_within(
            &circle(1.0),
            Vec2::ZERO,
            &circle(1.0),
            Vec2::new(3.0, 0.0),
            2.0,
        )
        .unwrap();
        assert!((c.depth + 1.0).abs() < EPS);
        assert!(
            contact_within(
                &circle(1.0),
                Vec2::ZERO,
                &circle(1.0),
                Vec2::new(5.0, 0.0),
                2.0
            )
            .is_none()
        );
        let b = contact_within(
            &rect(1.0, 1.0),
            Vec2::ZERO,
            &rect(1.0, 1.0),
            Vec2::new(0.0, 3.0),
            2.0,
        )
        .unwrap();
        assert_eq!(b.normal, Vec2::Y);
        assert!((b.depth + 1.0).abs() < EPS);
        let cb = contact_within(
            &circle(1.0),
            Vec2::new(0.0, 3.0),
            &rect(2.0, 1.0),
            Vec2::ZERO,
            2.0,
        )
        .unwrap();
        assert!((cb.depth + 1.0).abs() < EPS);
        assert!((cb.normal - Vec2::NEG_Y).length() < EPS);
        // Without a margin, separated pairs are not contacts.
        assert!(
            contact(
                &rect(1.0, 1.0),
                Vec2::ZERO,
                &rect(1.0, 1.0),
                Vec2::new(0.0, 3.0)
            )
            .is_none()
        );
    }
}
