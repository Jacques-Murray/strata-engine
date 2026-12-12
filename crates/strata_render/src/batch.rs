use crate::texture::TextureId;
use bytemuck::{Pod, Zeroable};
use strata_core::math::Vec2;

/// GPU vertex format for 2D sprites per SRS FR-2.1.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex2D {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl Vertex2D {
    const ATTRIBS: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x2,
        2 => Float32x4,
    ];

    /// Describes the memory layout of [`Vertex2D`] for a `wgpu` render pipeline.
    #[must_use]
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

/// UV rectangle in normalized `[0.0, 1.0]` texture coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct UvRect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Default for UvRect {
    fn default() -> Self {
        Self {
            min: Vec2::ZERO,
            max: Vec2::ONE,
        }
    }
}

/// A 2D quad draw command submitted to [`SpriteBatcher`].
///
/// With the `ecs` feature it is also a reflectable component (see
/// [`register_types`](crate::register_types)). Its `texture` is a runtime id, so a scene that
/// stores sprites must be loaded after its textures are created in the same order.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "ecs", derive(strata_ecs::Reflect))]
pub struct Sprite {
    pub texture: TextureId,
    pub position: Vec2,
    pub size: Vec2,
    pub rotation: f32,
    pub color: [f32; 4],
    pub uv: UvRect,
    /// Coarse render layer (sorted ascending).
    pub layer: i32,
    /// Depth within a layer (sorted back-to-front ascending).
    pub z: f32,
}

impl Sprite {
    /// Creates a new unrotated white sprite with full UV coverage.
    #[must_use]
    pub fn new(texture: TextureId, position: Vec2, size: Vec2) -> Self {
        Self {
            texture,
            position,
            size,
            rotation: 0.0,
            color: [1.0, 1.0, 1.0, 1.0],
            uv: UvRect::default(),
            layer: 0,
            z: 0.0,
        }
    }
}

/// Contiguous run of sprites sharing a single [`TextureId`] ready for `draw_indexed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrawRun {
    pub texture: TextureId,
    pub index_start: u32,
    pub index_count: u32,
}

/// Pre-allocated, zero-steady-state-allocation 2D sprite batcher per SRS FR-2.4 & NFR-5.3.
pub struct SpriteBatcher {
    max_quads: usize,
    /// Queued sprites paired with their submission order (used as the final sort key).
    sprites: Vec<(u32, Sprite)>,
    vertices: Vec<Vertex2D>,
    runs: Vec<DrawRun>,
    dropped_this_frame: usize,
}

impl SpriteBatcher {
    /// Allocates capacity for up to `max_quads` sprites without steady-state reallocations.
    #[must_use]
    pub fn new(max_quads: usize) -> Self {
        Self {
            max_quads,
            sprites: Vec::with_capacity(max_quads),
            vertices: Vec::with_capacity(max_quads * 4),
            runs: Vec::with_capacity(64),
            dropped_this_frame: 0,
        }
    }

    /// Returns whether indices require `u32` (`4 * max_quads > 65_535`) per SRS FR-2.4.
    #[must_use]
    pub const fn uses_u32_indices(&self) -> bool {
        self.max_quads * 4 > u16::MAX as usize
    }

    /// Returns the configured maximum quad capacity.
    #[must_use]
    pub const fn max_quads(&self) -> usize {
        self.max_quads
    }

    /// Clears queued sprites from the previous frame while preserving allocated heap capacity.
    pub fn begin(&mut self) {
        self.sprites.clear();
        self.vertices.clear();
        self.runs.clear();
        self.dropped_this_frame = 0;
    }

    /// Queues a sprite for batching. Drops excess sprites if `max_quads` is reached.
    pub fn draw(&mut self, sprite: Sprite) {
        if self.sprites.len() < self.max_quads {
            // `max_quads` is bounded by the vertex buffer, so the index always fits in `u32`.
            #[allow(clippy::cast_possible_truncation)]
            let seq = self.sprites.len() as u32;
            self.sprites.push((seq, sprite));
        } else {
            if self.dropped_this_frame == 0 {
                log::warn!(
                    "SpriteBatcher reached capacity ({} quads); dropping excess sprites this frame",
                    self.max_quads
                );
            }
            self.dropped_this_frame += 1;
        }
    }

    /// Returns how many sprites were dropped this frame because capacity was reached.
    #[must_use]
    pub const fn dropped_this_frame(&self) -> usize {
        self.dropped_this_frame
    }

    /// Sorts queued sprites deterministically per FR-2.5 (`layer`, `z`, `texture_id`),
    /// builds transformed quad vertices, and merges contiguous texture runs.
    pub fn prepare(&mut self) -> (&[Vertex2D], &[DrawRun]) {
        if self.sprites.is_empty() {
            return (&[], &[]);
        }

        // FR-2.5: deterministic sort by (layer ascending, z back-to-front ascending,
        // texture id), with submission order as the final key. This yields the same order as a
        // stable sort, but `sort_unstable_by` sorts in place without allocating (NFR-5.3),
        // whereas `sort_by` allocates a scratch buffer for large slices.
        self.sprites.sort_unstable_by(|(seq_a, a), (seq_b, b)| {
            a.layer
                .cmp(&b.layer)
                .then_with(|| a.z.total_cmp(&b.z))
                .then_with(|| a.texture.cmp(&b.texture))
                .then_with(|| seq_a.cmp(seq_b))
        });

        let mut current_texture = self.sprites[0].1.texture;
        let mut run_index_start: u32 = 0;
        let mut run_index_count: u32 = 0;

        for (_, sprite) in &self.sprites {
            if sprite.texture != current_texture {
                self.runs.push(DrawRun {
                    texture: current_texture,
                    index_start: run_index_start,
                    index_count: run_index_count,
                });
                current_texture = sprite.texture;
                run_index_start += run_index_count;
                run_index_count = 0;
            }

            Self::push_quad_vertices(&mut self.vertices, sprite);
            run_index_count += 6;
        }

        if run_index_count > 0 {
            self.runs.push(DrawRun {
                texture: current_texture,
                index_start: run_index_start,
                index_count: run_index_count,
            });
        }

        (&self.vertices, &self.runs)
    }

    fn push_quad_vertices(vertices: &mut Vec<Vertex2D>, sprite: &Sprite) {
        let half_w = sprite.size.x * 0.5;
        let half_h = sprite.size.y * 0.5;
        let (sin, cos) = sprite.rotation.sin_cos();

        let local_corners = [
            Vec2::new(-half_w, -half_h), // Bottom-left
            Vec2::new(half_w, -half_h),  // Bottom-right
            Vec2::new(half_w, half_h),   // Top-right
            Vec2::new(-half_w, half_h),  // Top-left
        ];

        // Note: wgpu UV origin (0,0) is top-left, while world +Y is up
        let uvs = [
            [sprite.uv.min.x, sprite.uv.max.y],
            [sprite.uv.max.x, sprite.uv.max.y],
            [sprite.uv.max.x, sprite.uv.min.y],
            [sprite.uv.min.x, sprite.uv.min.y],
        ];

        for i in 0..4 {
            let p = local_corners[i];
            let rotated_x = p.x * cos - p.y * sin + sprite.position.x;
            let rotated_y = p.x * sin + p.y * cos + sprite.position.y;

            vertices.push(Vertex2D {
                position: [rotated_x, rotated_y, sprite.z],
                uv: uvs[i],
                color: sprite.color,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batcher_merges_contiguous_same_texture_sprites() {
        let mut batcher = SpriteBatcher::new(100);
        assert!(!batcher.uses_u32_indices());

        let tex_a = TextureId(0);
        let tex_b = TextureId(1);

        batcher.begin();
        batcher.draw(Sprite::new(tex_a, Vec2::ZERO, Vec2::ONE));
        batcher.draw(Sprite::new(tex_a, Vec2::X, Vec2::ONE));
        batcher.draw(Sprite::new(tex_b, Vec2::Y, Vec2::ONE));
        batcher.draw(Sprite::new(tex_a, Vec2::NEG_X, Vec2::ONE));

        let (verts, runs) = batcher.prepare();
        assert_eq!(verts.len(), 16);
        // Same layer & z: sorted by texture_id -> 3 tex_a quads (18 indices) + 1 tex_b quad (6 indices)
        assert_eq!(runs.len(), 2);
        assert_eq!(
            runs[0],
            DrawRun {
                texture: tex_a,
                index_start: 0,
                index_count: 18
            }
        );
        assert_eq!(
            runs[1],
            DrawRun {
                texture: tex_b,
                index_start: 18,
                index_count: 6
            }
        );
    }

    #[test]
    fn batcher_respects_layer_ordering_over_texture_batching() {
        let mut batcher = SpriteBatcher::new(100);
        let tex_a = TextureId(0);
        let tex_b = TextureId(1);

        let mut s1 = Sprite::new(tex_a, Vec2::ZERO, Vec2::ONE);
        s1.layer = 0;
        let mut s2 = Sprite::new(tex_b, Vec2::ZERO, Vec2::ONE);
        s2.layer = 1;
        let mut s3 = Sprite::new(tex_a, Vec2::ZERO, Vec2::ONE);
        s3.layer = 2;

        batcher.begin();
        batcher.draw(s3);
        batcher.draw(s2);
        batcher.draw(s1);

        let (_verts, runs) = batcher.prepare();
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].texture, tex_a);
        assert_eq!(runs[1].texture, tex_b);
        assert_eq!(runs[2].texture, tex_a);
    }

    #[test]
    fn equal_keys_preserve_submission_order() {
        let mut batcher = SpriteBatcher::new(100);
        let tex = TextureId(0);

        batcher.begin();
        for i in 0..50u8 {
            batcher.draw(Sprite::new(tex, Vec2::new(f32::from(i), 0.0), Vec2::ONE));
        }

        let (verts, runs) = batcher.prepare();
        assert_eq!(runs.len(), 1);
        for (i, quad) in verts.chunks_exact(4).enumerate() {
            // Bottom-left corner sits at position.x - 0.5.
            #[allow(clippy::cast_precision_loss)]
            let expected = i as f32 - 0.5;
            assert!((quad[0].position[0] - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn drops_sprites_beyond_capacity() {
        let mut batcher = SpriteBatcher::new(2);
        let tex = TextureId(0);

        batcher.begin();
        for _ in 0..5 {
            batcher.draw(Sprite::new(tex, Vec2::ZERO, Vec2::ONE));
        }
        assert_eq!(batcher.dropped_this_frame(), 3);
        assert_eq!(batcher.prepare().0.len(), 8);

        batcher.begin();
        assert_eq!(batcher.dropped_this_frame(), 0);
    }

    #[test]
    fn uses_u32_indices_above_16383_quads() {
        let small = SpriteBatcher::new(10_000);
        assert!(!small.uses_u32_indices());

        let large = SpriteBatcher::new(20_000);
        assert!(large.uses_u32_indices());
    }
}
