//! Validate a closed convex polyhedron once at binding. Intersect its
//! half-spaces directly, without ray offsets or using shading normals.
use super::*;
use glam::DVec3;
use std::collections::BTreeMap;

pub(super) struct Boundary {
    pub medium: Medium,
    pub low: Vec3,
    pub high: Vec3,
    pub anchor: DVec3,
    pub planes: Vec<(DVec3, f64)>,
    pub grid: Option<Grid>,
}

impl Boundary {
    pub fn new(mesh: &crate::shape::Surface, medium: Medium) -> Result<Self, String> {
        // Weld exact positions, including duplicate vertices at material UV
        // seams. Opposite directed uses of every edge are required.
        let mut indices = BTreeMap::new();
        let mut vertices = Vec::new();
        let mut edges = BTreeMap::new();
        for face in 0..mesh.face_count() as u32 {
            let corners = mesh.face_positions(face).map(|p| {
                let key = p.to_array().map(|x| if x == 0. { 0 } else { x.to_bits() });
                *indices.entry(key).or_insert_with(|| {
                    vertices.push(p.as_dvec3());
                    vertices.len() - 1
                })
            });
            for i in 0..3 {
                let (a, b) = (corners[i], corners[(i + 1) % 3]);
                let used = edges.entry((a.min(b), a.max(b))).or_insert(0u8);
                let side = if a < b { 1 } else { 2 };
                if a == b || *used & side != 0 {
                    return Err("Volume requires a consistently wound manifold mesh".into());
                }
                *used |= side;
            }
        }
        if vertices.len() < 4
            || vertices.len() + mesh.face_count() != edges.len() + 2
            || edges.values().any(|&uses| uses != 3)
        {
            return Err("Volume requires one closed convex mesh".into());
        }
        let (low, high) = mesh.bounds();
        let anchor = vertices.iter().copied().sum::<DVec3>() / vertices.len() as f64;
        for point in &mut vertices {
            *point -= anchor;
        }
        let extent = high.as_dvec3() - low.as_dvec3();
        let mut planes = Vec::new();
        let mut winding = None;
        for face in 0..mesh.face_count() as u32 {
            let [a, b, c] = mesh.face_positions(face).map(|v| v.as_dvec3() - anchor);
            let normal = (b - a)
                .cross(c - a)
                .try_normalize()
                .ok_or("Degenerate volume triangle")?;
            let distance = normal.dot(a);
            let sign = *winding.get_or_insert(distance.signum());
            let (normal, distance) = (sign * normal, sign * distance);
            // Allow world-space f32 roundoff on transformed planar faces.
            let tolerance = normal.abs().dot(extent) * f64::from(16. * f32::EPSILON);
            if distance <= 0.
                || vertices
                    .iter()
                    .any(|&p| normal.dot(p) > distance + tolerance)
            {
                return Err("Volume boundary must be convex with nonzero interior".into());
            }
            planes.push((normal, distance));
        }
        // Flat-shaded boxes often contain many identical planes.
        planes.sort_unstable_by_key(|(n, d)| {
            [n.x, n.y, n.z, *d].map(|v| if v == 0. { 0 } else { v.to_bits() })
        });
        planes.dedup();
        Ok(Self {
            medium,
            low,
            high,
            anchor,
            planes,
            grid: None,
        })
    }

    pub fn segment(&self, origin: Vec3, dir: Vec3, limit: f32) -> Option<Span> {
        let mut start = 0f64;
        let mut end = f64::from(limit);
        let local = origin.as_dvec3() - self.anchor;
        let ray = dir.as_dvec3();
        // Cull rays against the world bounds before scanning a tessellated
        // hull. Simple boxes already have just six half-spaces.
        if self.planes.len() > 6 {
            let low = self.low.as_dvec3() - origin.as_dvec3();
            let high = self.high.as_dvec3() - origin.as_dvec3();
            for axis in 0..3 {
                if ray[axis] == 0. {
                    if low[axis] > 0. || high[axis] < 0. {
                        return None;
                    }
                } else {
                    let a = low[axis] / ray[axis];
                    let b = high[axis] / ray[axis];
                    start = start.max(a.min(b));
                    end = end.min(a.max(b));
                    if end <= start {
                        return None;
                    }
                }
            }
        }
        for &(normal, distance) in &self.planes {
            let plane = distance - normal.dot(local);
            let cosine = normal.dot(ray);
            if cosine < 0. {
                start = start.max(plane / cosine);
            } else if cosine > 0. {
                end = end.min(plane / cosine);
            } else if plane < 0. {
                return None;
            }
            if end <= start {
                return None;
            }
        }
        let length = self.amount(origin, dir, [start, end]);
        Some(Span {
            ends: [start, end],
            length,
            medium: self.medium,
            body: 0,
        })
    }

    /// How far it is through an even medium that does the same as this between two places.
    pub fn amount(&self, origin: Vec3, dir: Vec3, ends: [f64; 2]) -> f64 {
        match &self.grid {
            Some(grid) => grid.amount(origin, dir, ends, f64::INFINITY).0,
            None => ends[1] - ends[0],
        }
    }

    /// Where a ray has passed an amount of the medium.
    pub fn place(&self, origin: Vec3, dir: Vec3, span: Span, amount: f64) -> f64 {
        match &self.grid {
            Some(grid) => grid.amount(origin, dir, span.ends, amount).1,
            None => span.ends[0] + amount,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_octahedron_clips_parallel_rays_and_finite_segments() {
        let anchor = DVec3::new(1e5, 2., -3.);
        let planes = (0..8)
            .map(|mask| {
                let sign = |bit| if mask & bit == 0 { -1. } else { 1. };
                (DVec3::new(sign(1), sign(2), sign(4)), 1.)
            })
            .collect();
        let shape = Boundary {
            medium: Medium::default(),
            low: (anchor - DVec3::ONE).as_vec3(),
            high: (anchor + DVec3::ONE).as_vec3(),
            anchor,
            planes,
            grid: None,
        };
        let center = anchor.as_vec3();
        let origin = center + Vec3::new(0.25, 0., 3.);
        let span = shape.segment(origin, Vec3::NEG_Z, 3.).unwrap();
        assert_eq!((span.ends[0], span.length), (2.25, 0.75));
        let inside = shape.segment(center, Vec3::Z, f32::INFINITY).unwrap();
        assert_eq!((inside.ends[0], inside.length), (0., 1.));
        assert!(shape.segment(origin, Vec3::NEG_Z, 1.).is_none());
        assert!(shape.segment(origin, Vec3::X, f32::INFINITY).is_none());
    }
}
