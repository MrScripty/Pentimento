//! Smoke in the shape of an object.
use super::super::Piece;
use bevy::prelude::*;
use painting::{FaceSides, RayMesh, tip::noise3};
use pentimento_ipc::Smoke;
use pentimento_renderer as render;
use rayon::prelude::*;

/// Cells along the longest side in which the distance to the surface is looked up.
const COARSE: u32 = 32;
/// How far billows go in at most, as a share of the way to the middle.
const DEEPEST: f32 = 0.9;

/// What light meets where the smoke is thickest.
pub(super) fn fog(smoke: &Smoke, material: &StandardMaterial) -> render::Fog {
    let color = material.base_color.to_linear().to_vec3();
    let color = color.clamp(Vec3::ZERO, Vec3::ONE);
    // Light turns many times and loses some each time. So much has to stay that thick smoke
    // shows the chosen color, by the inverse of van de Hulst's formula for even light.
    let b = 1.139 + 1.17 * color;
    let root = (b * b - 0.556 * (1. - color))
        .max(Vec3::ZERO)
        .map(f32::sqrt);
    let dark = ((b - root) / 0.278).clamp(Vec3::ZERO, Vec3::ONE);
    let lost = dark * dark * (1. - smoke.forward);
    let lost = lost / (1. - smoke.forward * dark * dark);
    // Thick smoke is about as bright as a surface with the same glow.
    let glow = material.emissive.to_vec3() * dark.max(Vec3::splat(0.2));
    render::Fog {
        scattering: ((1. - lost) * smoke.thickness).to_array(),
        absorption: (lost * smoke.thickness).to_array(),
        emission: (glow * smoke.thickness).to_array(),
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

/// Layers of a noise on each other, each about half as large as the one before.
fn layers(at: Vec3, count: i32, noise: impl Fn(Vec3) -> f32) -> f32 {
    let weight = |i: i32| 0.5f32.powi(i);
    let layer = |i: i32| weight(i) * noise(at * 2.03f32.powi(i) + 17.3 * i as f32);
    (0..count).map(layer).sum::<f32>() / (0..count).map(weight).sum::<f32>()
}

/// Round heaps: one in the middle of each of many scattered balls, falling to zero.
fn heaps(at: Vec3) -> f32 {
    let mut nearest = 1f32;
    for i in 0..27 {
        let near = UVec3::new(i % 3, i / 3 % 3, i / 9).as_vec3() - 1.;
        let cell = at.floor() + near;
        // At whole numbers the noise is a random one.
        let place = [0., 1013., 2029.].map(|other| noise3(cell + other));
        nearest = nearest.min((cell + Vec3::from(place)).distance_squared(at));
    }
    1. - nearest.sqrt()
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Turn an object into the box around it, and fill that with smoke in its shape.
pub(super) fn fill(piece: &mut Piece, smoke: &Smoke) -> Result<(), String> {
    let fault = || format!("{} has to be closed and solid to hold smoke.", piece.name);
    // Billows are as round in the world however the object is stretched.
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
    let size = smoke.size * extent.max_element();
    let hollow = smoke.uneven * DEEPEST * deepest;
    let values = cells.fill(|at| {
        // Billows swell up to the surface of the object, with valleys between them.
        let depth = coarse.look_up(&depths, at) + 0.5 * cell;
        if depth <= 0. || depth >= hollow + edge {
            return f32::from(depth > 0.);
        }
        let at = (at - middle) / size + other;
        let billow = ((layers(at, 3, heaps) - 0.25) / 0.55).clamp(0., 1.);
        let near = smooth((depth - hollow * (1. - billow)) / edge);
        if near <= 0. || near >= 1. {
            return near;
        }
        // Wisps come off where the smoke is thin.
        let taken = 0.5 * smoke.uneven * layers(at * 4. + 9.1, 5, noise3) * (1. - near);
        ((near - taken) / (1. - taken)).max(0.)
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
    fn thick_smoke_shows_the_color_of_its_object() {
        let color = LinearRgba::rgb(0.8, 0.5, 0.1);
        let material = StandardMaterial::from(Color::from(color));
        let smoke = Smoke {
            thickness: 300.,
            ..even()
        };
        let mut piece = super::super::super::piece(&Cuboid::from_length(2.).mesh().build());
        let mut piece = piece.as_mut().map(std::mem::take).unwrap();
        fill(&mut piece, &smoke).unwrap();
        let scene = render::Scene {
            meshes: vec![render::Mesh {
                positions: piece.positions,
                indices: piece.indices,
                density: piece.density,
                ..default()
            }],
            materials: vec![render::Material {
                fog: Some(fog(&smoke, &material)),
                ..default()
            }],
            ..default()
        };
        let mut renderer = render::Renderer::new(scene, render::Lights::default()).unwrap();
        let mut job = render::Job::default();
        let view = &mut job.settings;
        (view.width, view.height, view.samples, view.bounces) = (8, 8, 256, 1);
        (view.eye, view.target) = ([0., 0., 5.], [0.; 3]);
        (view.vertical_fov, view.denoise) = (8., false);
        let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
        let sum = frame
            .pixels()
            .map(|p| Vec4::from(p).truncate())
            .sum::<Vec3>()
            / 64.;
        // Even light makes it the color on the whole, and darker where one looks straight in.
        // After Chandrasekhar that is 1 - s H(1), with Hapke's approximation of H.
        let darkest = Vec3::new(0.757, 0.441, 0.084);
        assert!(sum.abs_diff_eq(darkest, 0.03), "{sum}");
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
