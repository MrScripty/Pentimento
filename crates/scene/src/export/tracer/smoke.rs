//! Smoke in the shape of an object.
use super::super::Piece;
use bevy::prelude::*;
use painting::{FaceSides, RayMesh, tip::noise3};
use pentimento_ipc::Smoke;
use pentimento_renderer as render;
use rayon::prelude::*;

/// Cells along the longest side in which the distance to the surface is looked up.
const COARSE: u32 = 32;
/// Each is half as large as the one before.
const OCTAVES: usize = 5;

/// What light meets where the smoke is thickest.
pub(super) fn fog(smoke: &Smoke, material: &StandardMaterial) -> render::Fog {
    let color = material.base_color.to_linear().to_vec3();
    let color = color.clamp(Vec3::ZERO, Vec3::ONE);
    // Thick smoke is as bright as a surface with the same glow.
    let glow = material.emissive.to_vec3() * smoke.thickness;
    render::Fog {
        scattering: (color * smoke.thickness).to_array(),
        absorption: ((1. - color) * smoke.thickness).to_array(),
        emission: glow.to_array(),
        anisotropy: smoke.forward,
    }
}

/// Values at the centers of cells between two corners.
struct Cells {
    low: Vec3,
    cell: Vec3,
    size: [u32; 3],
}

impl Cells {
    fn new(low: Vec3, high: Vec3, most: u32) -> Self {
        let extent = high - low;
        let side = extent.max_element() / most as f32;
        let size = (extent / side).round().as_uvec3().max(UVec3::ONE);
        Self {
            low,
            cell: extent / size.as_vec3(),
            size: size.to_array(),
        }
    }

    fn fill(&self, value: impl Fn(Vec3) -> f32 + Sync) -> Vec<f32> {
        let [x, y, z] = self.size;
        let at = |i: u32| {
            let cell = UVec3::new(i % x, i / x % y, i / x / y).as_vec3() + 0.5;
            value(self.low + cell * self.cell)
        };
        (0..x * y * z).into_par_iter().map(at).collect()
    }

    fn look_up(&self, values: &[f32], at: Vec3) -> f32 {
        let size = UVec3::from(self.size);
        let place = (at - self.low) / self.cell - 0.5;
        let place = place.clamp(Vec3::ZERO, (size - 1).as_vec3());
        let (low, part) = (place.as_uvec3(), place.fract());
        let high = (low + 1).min(size - 1);
        let value = |x, y, z| values[(x + size.x * (y + size.y * z)) as usize];
        let line = |y, z| value(low.x, y, z).lerp(value(high.x, y, z), part.x);
        let plane = |z| line(low.y, z).lerp(line(high.y, z), part.y);
        plane(low.z).lerp(plane(high.z), part.z)
    }
}

/// How far it is to the surface from inside. Negative outside.
fn depth(mesh: &RayMesh, outward: f32, at: Vec3) -> f32 {
    let (mut inside, mut nearest) = (0, f32::INFINITY);
    let mut count = 0;
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                // Along the edges, the faces and the corners of a cube. A little off, so
                // that no ray runs along an edge between two faces.
                let dir = Vec3::new(x as f32, y as f32, z as f32);
                if dir == Vec3::ZERO {
                    continue;
                }
                count += 1;
                let dir = (dir + Vec3::new(0.0013, 0.0029, 0.0007)).normalize();
                let Some(hit) = mesh.raycast(at, dir, f32::INFINITY, FaceSides::Both) else {
                    continue;
                };
                let [a, b, c] = mesh.face_positions(hit.point.face);
                inside += i32::from((b - a).cross(c - a).dot(dir) * outward > 0.);
                nearest = nearest.min(hit.t);
            }
        }
    }
    if 2 * inside > count {
        nearest
    } else {
        -nearest.min(f32::MAX)
    }
}

/// Large billows with smaller ones on them, from zero to one.
fn billows(at: Vec3) -> f32 {
    let (mut sum, mut all, mut weight, mut scale) = (0., 0., 1., 1.);
    for i in 0..OCTAVES {
        sum += weight * noise3(at * scale + 17.3 * i as f32);
        all += weight;
        weight *= 0.5;
        scale *= 2.03;
    }
    // Sums of noise keep to the middle.
    ((sum / all - 0.3) / 0.4).clamp(0., 1.)
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Turn an object into the box around it, and fill that with smoke in its shape.
pub(super) fn fill(piece: &mut Piece, smoke: &Smoke) -> Result<(), String> {
    let fault = || format!("{} has to be closed and solid to hold smoke.", piece.name);
    // Billows are as large in the world however the object is stretched.
    let scale = piece.place.scale.abs().max(Vec3::splat(f32::MIN_POSITIVE));
    let points = piece.positions.iter().map(|p| Vec3::from(*p));
    let (low, high) = points.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), p| {
        (low.min(p), high.max(p))
    });
    let extent = (high - low) * scale;
    if extent.min_element() <= 1e-6 * extent.max_element() {
        return Err(fault());
    }
    let points = piece
        .positions
        .iter()
        .map(|p| Vec3::from(*p) * scale)
        .collect();
    let faces = piece.indices.as_chunks::<3>().0.to_vec();
    let mesh = RayMesh::new(points, faces, Vec::new()).map_err(|_| fault())?;
    let volume = |face| {
        let [a, b, c] = mesh.face_positions(face).map(|p| p - low * scale);
        f64::from(a.dot(b.cross(c)))
    };
    let volume = (0..mesh.face_count() as u32).map(volume).sum::<f64>();
    let outward = volume.signum() as f32;

    let coarse = Cells::new(low * scale, high * scale, smoke.detail.min(COARSE));
    let depths = coarse.fill(|at| depth(&mesh, outward, at));
    let deepest = depths.iter().copied().fold(0., f32::max);
    if deepest <= 0. {
        return Err(fault());
    }
    let cells = Cells::new(low * scale, high * scale, smoke.detail);
    let bytes = cells.size.iter().map(|n| u64::from(*n)).product::<u64>() * 8;
    painting::memory::room_for(bytes).map_err(|e| e.to_string())?;
    // The smoke ends where the surface is, as sharply as the cells allow.
    let cell = cells.cell.max_element();
    let edge = (smoke.softness * deepest).max(cell);
    let middle = (low + high) * 0.5 * scale;
    let other = UVec3::new(smoke.seed, smoke.seed / 1009, smoke.seed / 1_018_081) % 1009;
    let other = other.as_vec3() * 3.7;
    let values = cells.fill(|at| {
        let near = smooth((coarse.look_up(&depths, at) + 0.5 * cell) / edge);
        if near <= 0. {
            return 0.;
        }
        if smoke.uneven <= 0. {
            return near;
        }
        let at = (at - middle) / smoke.size + other;
        // Billows take most where the smoke begins, and leave its middle whole.
        let taken = (smoke.uneven * 1.2 * billows(at)).min(0.95);
        let left = ((near - taken) / (1. - taken)).clamp(0., 1.);
        left * (1. - 0.7 * smoke.uneven * billows(at * 0.5 + 91.7))
    });
    piece.density = Some(render::Density {
        size: cells.size,
        values,
    });
    let corner = |i: usize| {
        let far = BVec3::new(i & 1 != 0, i & 2 != 0, i & 4 != 0);
        Vec3::select(far, high, low).to_array()
    };
    piece.positions = (0..8).map(corner).collect();
    piece.indices = vec![
        0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4, 6,
        1, 3, 5, 3, 7, 5,
    ];
    (piece.normals, piece.uvs, piece.colors) = default();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ball() -> Piece {
        let mesh = Sphere::new(0.5).mesh().ico(4).unwrap();
        Piece {
            place: Transform::from_xyz(3., 0., 0.).with_scale(Vec3::new(2., 2., 4.)),
            ..super::super::super::piece(&mesh).unwrap()
        }
    }

    fn even() -> Smoke {
        Smoke {
            uneven: 0.,
            softness: 0.,
            detail: 64,
            ..default()
        }
    }

    #[test]
    fn smoke_has_the_shape_and_the_size_of_its_object() {
        let mut piece = ball();
        fill(&mut piece, &even()).unwrap();
        let density = piece.density.unwrap();
        assert_eq!(density.size, [32, 32, 64]);
        let share = density.values.iter().sum::<f32>() / density.values.len() as f32;
        // A ball fills this much of its box.
        assert!(
            (share - std::f32::consts::FRAC_PI_6).abs() < 0.03,
            "{share}"
        );
        assert_eq!((piece.positions.len(), piece.indices.len()), (8, 36));
        let [low, high] = [piece.positions[0], piece.positions[7]].map(Vec3::from);
        assert!(low.abs_diff_eq(Vec3::splat(-0.5), 0.01) && high.abs_diff_eq(-low, 0.01));
    }

    #[test]
    fn a_box_is_full_and_billows_take_some_away() {
        let cube = || super::super::super::piece(&Cuboid::from_length(1.).mesh().build()).unwrap();
        let mut piece = cube();
        fill(&mut piece, &even()).unwrap();
        let full = piece.density.unwrap().values;
        assert!(
            full.iter().all(|v| *v == 1.),
            "{:?}",
            full.iter().copied().reduce(f32::min)
        );
        let sum = |seed, uneven| {
            let mut piece = cube();
            let smoke = Smoke {
                seed,
                uneven,
                detail: 48,
                ..default()
            };
            fill(&mut piece, &smoke).unwrap();
            let values = piece.density.unwrap().values;
            assert!(values.iter().all(|v| (0. ..=1.).contains(v)));
            values.iter().sum::<f32>() / values.len() as f32
        };
        let [smooth, some, much] = [0., 0.5, 1.].map(|uneven| sum(1, uneven));
        assert!(
            smooth > some && some > much && much > 0.01,
            "{smooth} {some} {much}"
        );
        assert_ne!(sum(1, 1.), sum(2, 1.));
    }

    #[test]
    fn sheets_and_open_shapes_hold_no_smoke() {
        let sheet = Rectangle::new(1., 1.).mesh().build();
        let mut piece = super::super::super::piece(&sheet).unwrap();
        let message = fill(&mut piece, &even()).unwrap_err();
        assert!(message.contains("closed"), "{message}");
    }
}
