//! Hair, fur and grass: round threads much thinner than a pixel, made of straight pieces.
use glam::{Vec2, Vec3};
use painting::{RayIndex, SurfaceHit, SurfaceMeshError, SurfacePoint, step_of};

pub(crate) struct Strands {
    points: Vec<Vec3>,
    /// The same points at later moments, as in [`painting::RayMesh::moving`].
    later: Vec<Vec<Vec3>>,
    radii: Vec<f32>,
    /// The first point of each piece. The next point is its end.
    pieces: Vec<u32>,
    uvs: Vec<[f32; 2]>,
    index: RayIndex,
}

/// Pieces reach over their ends by this part of their radius, to close the gap on the
/// outside of a bend.
const OVERLAP: f32 = 0.25;

/// A piece of a strand with its radius at both ends.
#[derive(Clone, Copy)]
pub(crate) struct Piece {
    pub ends: [Vec3; 2],
    pub radii: [f32; 2],
}

/// Where a ray is nearest to the middle of a piece.
#[derive(Clone, Copy)]
pub(crate) struct Touch {
    /// In lengths of the direction of the ray.
    pub t: f32,
    /// From one end of the piece to the other.
    pub along: f32,
    /// From one side of the strand to the other, -1 to 1, as `h` in Chiang et al. 2016.
    pub across: f32,
}

impl Piece {
    /// A strand looks like a ribbon that faces the ray. That is right for something so thin,
    /// and keeps the place across the strand, which its light needs.
    pub fn touch(&self, origin: Vec3, dir: Vec3, limit: f32) -> Option<Touch> {
        let [a, b] = self.ends;
        let (e, w) = (b - a, origin - a);
        let (dd, de, ee) = (dir.dot(dir), dir.dot(e), e.dot(e));
        let (dw, ew) = (dir.dot(w), e.dot(w));
        let apart = dd * ee - de * de;
        if apart <= 1e-6 * dd * ee {
            return None;
        }
        let t = (de * ew - ee * dw) / apart;
        if t.is_nan() || t <= 0. || t >= limit {
            return None;
        }
        let along = (ew + de * t) / ee;
        let inside = along.clamp(0., 1.);
        let radius = self.radii[0] + (self.radii[1] - self.radii[0]) * inside;
        let over = (along - inside).abs() * ee.sqrt();
        if radius <= 0. || over > OVERLAP * radius {
            return None;
        }
        // Both are on the line that is at right angles to the ray and to the piece.
        let side = e.cross(-dir);
        let across = -(w + dir * t - e * along).dot(side) / side.length();
        (across.abs() <= radius).then_some(Touch {
            t,
            along: inside,
            across: across / radius,
        })
    }
}

impl Strands {
    /// `counts` are the points of each strand.
    pub fn new(
        points: Vec<Vec3>,
        later: Vec<Vec<Vec3>>,
        counts: &[u32],
        mut radii: Vec<f32>,
        uvs: Vec<[f32; 2]>,
    ) -> Result<Self, SurfaceMeshError> {
        if radii.len() == 1 {
            radii.resize(points.len(), radii[0]);
        }
        let mut pieces = Vec::with_capacity(points.len());
        let mut first = 0;
        for &count in counts {
            pieces.extend(first..first + count - 1);
            first += count;
        }
        if first as usize != points.len() || radii.len() != points.len() {
            return Err(SurfaceMeshError::Indices);
        }
        let start = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        let boxed = |&piece: &u32| {
            let piece = piece as usize;
            let room = Vec3::splat(radii[piece].max(radii[piece + 1]) * (1. + OVERLAP));
            let places = std::iter::once(&points).chain(&later);
            let ends = places.flat_map(|p| [p[piece], p[piece + 1]]);
            let grow = |(low, high): (Vec3, Vec3), p: Vec3| (low.min(p - room), high.max(p + room));
            ends.fold(start, grow)
        };
        let boxes: Vec<_> = pieces.iter().map(boxed).collect();
        Ok(Self {
            index: RayIndex::pieces(&boxes)?,
            points,
            later,
            radii,
            pieces,
            uvs,
        })
    }

    pub fn piece(&self, number: u32, moment: f32) -> Piece {
        let i = self.pieces[number as usize] as usize;
        let ends = if self.later.is_empty() {
            [self.points[i], self.points[i + 1]]
        } else {
            let (step, part) = step_of(moment, self.later.len());
            let from = match step {
                0 => &self.points,
                _ => &self.later[step - 1],
            };
            let to = &self.later[step];
            [i, i + 1].map(|i| from[i] + (to[i] - from[i]) * part)
        };
        Piece {
            ends,
            radii: [self.radii[i], self.radii[i + 1]],
        }
    }

    /// The last number of the place is how far across the strand it is.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, limit: f32, moment: f32) -> Option<SurfaceHit> {
        self.index.nearest(origin, dir, limit, |face, limit| {
            let touch = self.piece(face, moment).touch(origin, dir, limit)?;
            let point = SurfacePoint {
                face,
                position: origin + dir * touch.t,
                barycentric: Vec3::new(1. - touch.along, touch.along, touch.across),
            };
            Some((touch.t, SurfaceHit { t: touch.t, point }))
        })
    }

    pub fn radius(&self, point: &SurfacePoint) -> f32 {
        let first = self.pieces[point.face as usize] as usize;
        let w = point.barycentric;
        self.radii[first] * w.x + self.radii[first + 1] * w.y
    }

    pub fn corners(&self, number: u32) -> [u32; 3] {
        let first = self.pieces[number as usize];
        [first, first + 1, first + 1]
    }

    pub fn count(&self) -> usize {
        self.pieces.len()
    }

    pub fn index(&self) -> &RayIndex {
        &self.index
    }

    pub fn later(&self) -> &[Vec<Vec3>] {
        &self.later
    }

    pub fn uvs(&self) -> &[[f32; 2]] {
        &self.uvs
    }

    pub fn face_uvs(&self, number: u32) -> Option<[Vec2; 3]> {
        let uv = |i: u32| Vec2::from(self.uvs[i as usize]);
        (!self.uvs.is_empty()).then(|| self.corners(number).map(uv))
    }
}

/// Where the strands go at each of their points.
pub(crate) fn directions(points: &[Vec3], counts: &[u32]) -> Vec<Vec3> {
    let mut out = Vec::with_capacity(points.len());
    let mut first = 0;
    for &count in counts {
        let strand = &points[first..first + count as usize];
        out.extend((0..strand.len()).map(|i| {
            let way = |i: usize| (strand[i + 1] - strand[i]).normalize_or_zero();
            let before = if i == 0 { Vec3::ZERO } else { way(i - 1) };
            let after = if i + 1 == strand.len() {
                Vec3::ZERO
            } else {
                way(i)
            };
            (before + after).normalize_or(if i == 0 { Vec3::Y } else { before })
        }));
        first += count as usize;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_finds_the_place_along_and_across_a_strand() {
        let piece = Piece {
            ends: [Vec3::new(-1., 0., 0.), Vec3::new(1., 0., 0.)],
            radii: [0.2, 0.1],
        };
        let touch = |x: f32, y: f32| piece.touch(Vec3::new(x, y, 3.), Vec3::NEG_Z, 9.);
        let middle = touch(0., 0.).unwrap();
        assert_eq!((middle.t, middle.along, middle.across), (3., 0.5, 0.));
        let side = touch(0., 0.075).unwrap();
        assert!((side.across.abs() - 0.5).abs() < 1e-6);
        assert_eq!(touch(0., -0.075).unwrap().across, -side.across);
        assert!(touch(0., 0.16).is_none() && touch(1.1, 0.).is_none());
        assert!(touch(-0.95, 0.19).is_some());
        // Along the strand there is nothing to see.
        assert!(piece.touch(Vec3::NEG_X * 3., Vec3::X, 9.).is_none());
        // Longer directions count in their own length.
        let far = piece.touch(Vec3::Z * 3., Vec3::NEG_Z * 2., 9.).unwrap();
        assert_eq!(far.t, 1.5);
    }

    #[test]
    fn strands_bend_without_gaps_and_keep_apart() {
        let bow = |z: f32| {
            (0..9).map(move |i| {
                let turn = i as f32 * 0.3;
                Vec3::new(turn.cos(), turn.sin(), z)
            })
        };
        let points: Vec<Vec3> = bow(0.).chain(bow(-1.)).collect();
        let counts = [9, 9];
        let along = directions(&points, &counts);
        assert!(along[4].dot(points[4]).abs() < 1e-5);
        let strands = Strands::new(points, vec![], &counts, vec![0.01], vec![]).unwrap();
        assert_eq!(strands.count(), 16);
        for i in 1..240 {
            // Through the chord, where the ribbon is.
            let turn = i as f32 * 0.01;
            let step = (turn / 0.3).floor() * 0.3 + 0.15;
            let size = 0.15f32.cos() / (turn - step).cos();
            let from = Vec3::new(size * turn.cos(), size * turn.sin(), 1.);
            let hit = strands.raycast(from, Vec3::NEG_Z, 9., 0.).unwrap();
            assert!((hit.t - 1.).abs() < 1e-5 && hit.point.face < 8);
            assert!(strands.raycast(from * 1.05, Vec3::NEG_Z, 9., 0.).is_none());
        }
    }
}
