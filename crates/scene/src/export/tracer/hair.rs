//! Hair that grows on the surface of an object.
use super::super::Piece;
use bevy::math::Affine3A;
use bevy::prelude::*;
use pentimento_ipc::Hair;
use pentimento_renderer as render;
use rayon::prelude::*;
use std::collections::HashMap;
use std::f32::consts::TAU;

/// How many strands come together in a tuft.
const TUFT: usize = 24;
/// What is left of the thickness at the tip.
const TIP: f32 = 0.2;
/// That of human hair.
const IOR: f32 = 1.55;
/// How steeply hair stands on the skin at least, so that it doesn't go through.
const LEAST_RISE: f32 = 0.08;

/// The hair of an object. Smoke takes the place of its surface, so nothing grows on it.
pub(super) fn of(waves: &crate::waves::Waves) -> Option<Hair> {
    waves.hair.filter(|_| waves.smoke.is_none())
}

/// The look of hair on a surface with another one. The color is that at the root.
pub(super) fn look(skin: &render::Material, hair: &Hair) -> render::Material {
    render::Material {
        base_color: skin.base_color,
        base_texture: skin.base_texture,
        uv_transform: skin.uv_transform,
        roughness: hair.roughness,
        hair: render::Hair {
            around: hair.roughness,
            ..default()
        },
        ior: IOR,
        ..default()
    }
}

/// A random number for each strand and purpose. After Jarzynski and Olano 2020.
fn chance(strand: usize, seed: u32, use_of: u32) -> f32 {
    let mut v = [strand as u32, seed, use_of]
        .map(|v| v.wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
    for _ in 0..2 {
        v[0] = v[0].wrapping_add(v[1].wrapping_mul(v[2]));
        v[1] = v[1].wrapping_add(v[2].wrapping_mul(v[0]));
        v[2] = v[2].wrapping_add(v[0].wrapping_mul(v[1]));
        v = v.map(|v| v ^ (v >> 16));
    }
    (v[0] >> 8) as f32 / (1 << 24) as f32
}

/// Where a strand grows, as shares of the corners of a face.
struct Root {
    corners: [usize; 3],
    shares: Vec3,
}

impl Root {
    fn blend<const N: usize>(&self, values: &[[f32; N]]) -> [f32; N] {
        let w = self.shares.to_array();
        let sum = |i| (0..3).map(|k| values[self.corners[k]][i] * w[k]).sum();
        std::array::from_fn(sum)
    }
}

/// The surface in the world at one moment.
struct Skin<'a> {
    place: Affine3A,
    positions: &'a [[f32; 3]],
    normals: &'a [[f32; 3]],
}

impl Skin<'_> {
    fn at(&self, vertex: usize) -> Vec3 {
        self.place.transform_point3(self.positions[vertex].into())
    }

    /// The place of a root with the normal and a direction that stays with the face.
    fn frame(&self, root: &Root) -> (Vec3, Mat3) {
        let [a, b, c] = root.corners.map(|i| self.at(i));
        let w = root.shares;
        // Mirrored objects have their faces the other way round.
        let side = self.place.matrix3.determinant().signum();
        let mut up = (b - a).cross(c - a) * side;
        if !self.normals.is_empty() {
            let normal = Vec3::from(root.blend(self.normals));
            let turned = self.place.matrix3.inverse().transpose() * normal;
            up = turned.try_normalize().unwrap_or(up);
        }
        let up = up.normalize_or(Vec3::Y);
        let along = (b - a) - up * up.dot(b - a);
        let along = along
            .try_normalize()
            .unwrap_or_else(|| up.any_orthonormal_vector());
        (
            a * w.x + b * w.y + c * w.z,
            Mat3::from_cols(along, up.cross(along), up),
        )
    }

    /// The strands by themselves, before they come together.
    fn strands(&self, roots: &[Root], hair: &Hair, length: f32, points: usize) -> Vec<Vec3> {
        let mut out = vec![Vec3::ZERO; roots.len() * points];
        let strands = out.par_chunks_mut(points).zip(roots).enumerate();
        strands.for_each(|(i, (strand, root))| {
            let chance = |use_of| chance(i, hair.seed, use_of);
            let (start, frame) = self.frame(root);
            let up = frame.z_axis;
            let turn = Vec2::from_angle(TAU * chance(3));
            let aside = frame.x_axis * turn.x + frame.y_axis * turn.y;
            let way = up + aside * (hair.uneven * chance(4).sqrt());
            let length = length * (1. - 0.6 * hair.uneven * chance(5));
            let (begin, turns) = (TAU * chance(6), 1. + 4. * hair.curl);
            let mut place = start;
            for (j, point) in strand.iter_mut().enumerate() {
                let part = j as f32 / (points - 1) as f32;
                if j > 0 {
                    let mut way = way + Vec3::NEG_Y * (3. * hair.droop * part);
                    let rise = way.dot(up);
                    let least = LEAST_RISE * way.length();
                    if rise < least {
                        way += up * (least - rise);
                    }
                    place += way.normalize_or(up) * (length / (points - 1) as f32);
                }
                let circle = Vec2::from_angle(begin + TAU * turns * part);
                let wide = 0.1 * hair.curl * length * (3. * part).min(1.);
                *point = place + (frame.x_axis * circle.x + frame.y_axis * circle.y) * wide;
            }
        });
        out
    }
}

/// The strand in the middle of the tuft of each strand.
fn leaders(places: &[Vec3], area: f32) -> Vec<u32> {
    let count = places.len().div_ceil(TUFT);
    // Leaders are as far from each other as even squares, more or less.
    let cell = (area / count as f32).sqrt().max(1e-9) * 1.5;
    let of = |p: Vec3| (p / cell).floor().as_ivec3();
    let mut cells = HashMap::<IVec3, Vec<u32>>::new();
    for leader in 0..count {
        // Strands go on along the surface, so that these are spread over all of it.
        let leader = leader * TUFT;
        cells
            .entry(of(places[leader]))
            .or_default()
            .push(leader as u32);
    }
    let nearest = |(i, place): (usize, &Vec3)| {
        let middle = of(*place);
        let near =
            (0..27).filter_map(|k| cells.get(&(middle + IVec3::new(k % 3, k / 3 % 3, k / 9) - 1)));
        let far = |leader: u32| places[leader as usize].distance_squared(*place);
        let best = near.flatten().min_by(|a, b| far(**a).total_cmp(&far(**b)));
        best.copied().unwrap_or(i as u32)
    };
    places.par_iter().enumerate().map(nearest).collect()
}

/// Strands that are spread evenly over the surface of a piece, in the world.
pub(super) fn grow(piece: &Piece, hair: &Hair) -> Result<render::Mesh, String> {
    let skin = Skin {
        place: piece.place.compute_affine(),
        positions: &piece.positions,
        normals: &piece.normals,
    };
    let count = hair.count as usize;
    let points = if hair.curl > 0. { 24 } else { 9 };
    let moments = piece.moves.len() + 1;
    let bytes = count * points * (12 * moments + 12 + 16 + 8 + 4);
    painting::memory::room_for(4 * bytes as u64).map_err(|e| e.to_string())?;

    let faces = piece.indices.as_chunks::<3>().0;
    let mut area = 0f64;
    let sums: Vec<f64> = faces
        .iter()
        .map(|face| {
            let [a, b, c] = face.map(|i| skin.at(i as usize));
            area += f64::from(0.5 * (b - a).cross(c - a).length());
            area
        })
        .collect();
    if !area.is_finite() || area <= 0. {
        return Err(format!("{} has no surface for hair", piece.name));
    }
    let roots: Vec<Root> = (0..count)
        .into_par_iter()
        .map(|i| {
            let chance = |use_of| chance(i, hair.seed, use_of);
            let place = (i as f64 + f64::from(chance(0))) / count as f64 * area;
            let face = sums
                .partition_point(|sum| *sum <= place)
                .min(faces.len() - 1);
            let (r, v) = (chance(1).sqrt(), chance(2));
            Root {
                corners: faces[face].map(|i| i as usize),
                shares: Vec3::new(1. - r, r * (1. - v), r * v),
            }
        })
        .collect();

    let corners = (0..skin.positions.len()).map(|i| skin.at(i));
    let (low, high) = corners.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| {
        (a.min(p), b.max(p))
    });
    let length = hair.length * (high - low).max_element();
    let mut shape = skin.strands(&roots, hair, length, points);
    let starts: Vec<Vec3> = shape.iter().step_by(points).copied().collect();
    let leaders = (hair.clump > 0.).then(|| leaders(&starts, area as f32));
    let gather = |shape: &mut Vec<Vec3>| {
        let Some(leaders) = &leaders else {
            return;
        };
        let alone = shape.clone();
        let strands = shape.par_chunks_mut(points).zip(leaders);
        strands.for_each(|(strand, leader)| {
            let leader = &alone[*leader as usize * points..][..points];
            for (j, point) in strand.iter_mut().enumerate() {
                let part = j as f32 / (points - 1) as f32;
                *point = point.lerp(leader[j], 0.9 * hair.clump * part);
            }
        });
    };
    gather(&mut shape);
    let moves = piece.moves.iter().map(|step| {
        let skin = Skin {
            place: step.transform,
            positions: match step.positions.is_empty() {
                true => skin.positions,
                false => &step.positions,
            },
            normals: match step.positions.is_empty() {
                true => skin.normals,
                false => &step.normals,
            },
        };
        let mut shape = skin.strands(&roots, hair, length, points);
        gather(&mut shape);
        render::Move {
            positions: flat(shape),
            ..default()
        }
    });
    let radius = 0.0005 * hair.thickness;
    let taper = |j: usize| radius * (1. - (1. - TIP) * j as f32 / (points - 1) as f32);
    fn spread<const N: usize>(all: &[[f32; N]], roots: &[Root], points: usize) -> Vec<[f32; N]> {
        let of = |root: &Root| std::iter::repeat_n(root.blend(all), points);
        match all.is_empty() {
            true => Vec::new(),
            false => roots.iter().flat_map(of).collect(),
        }
    }
    Ok(render::Mesh {
        name: format!("{} hair", piece.name),
        moves: moves.collect(),
        uvs: spread(&piece.uvs, &roots, points),
        colors: spread(&piece.colors, &roots, points),
        strands: Some(render::Strands {
            points: vec![points as u32; count],
            radii: (0..count).flat_map(|_| (0..points).map(taper)).collect(),
        }),
        positions: flat(shape),
        ..default()
    })
}

fn flat(points: Vec<Vec3>) -> Vec<[f32; 3]> {
    points.into_iter().map(|p| p.to_array()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ball() -> Piece {
        super::super::super::piece(&Sphere::new(1.).mesh().uv(48, 32)).unwrap()
    }

    fn strands(mesh: &render::Mesh) -> Vec<Vec<Vec3>> {
        let count = mesh.strands.as_ref().unwrap().points[0] as usize;
        let strand = |s: &[[f32; 3]]| s.iter().map(|p| Vec3::from(*p)).collect();
        mesh.positions.chunks(count).map(strand).collect()
    }

    #[test]
    fn hair_covers_a_ball_evenly_and_stays_outside() {
        let hair = Hair {
            count: 8000,
            droop: 1.,
            curl: 0.,
            ..default()
        };
        let mesh = grow(&ball(), &hair).unwrap();
        let all = strands(&mesh);
        assert_eq!(all.len(), 8000);
        let upper = all.iter().filter(|s| s[0].y > 0.5).count() as f32 / 8000.;
        assert!((upper - 0.25).abs() < 0.01, "{upper}");
        let (mut roots, mut tips) = (0., 0.);
        for strand in &all {
            assert!((strand[0].length() - 1.).abs() < 0.01);
            assert!(strand.iter().all(|p| p.length() > 0.985), "{strand:?}");
            let long: f32 = strand.windows(2).map(|p| p[0].distance(p[1])).sum();
            assert!(long > 0.15 && long < 0.37, "{long}");
            (roots, tips) = (roots + strand[0].y, tips + strand.last().unwrap().y);
        }
        assert!(tips < roots - 0.1 * 8000., "it hangs down");
        let radii = &mesh.strands.unwrap().radii;
        assert!((radii[0] - 0.001).abs() < 1e-9 && radii[8] < 0.3 * radii[0]);
    }

    #[test]
    fn tufts_come_together_at_their_tips() {
        let spread = |clump: f32| {
            let hair = Hair {
                count: 4800,
                droop: 0.,
                clump,
                ..default()
            };
            let tips: Vec<Vec3> = strands(&grow(&ball(), &hair).unwrap())
                .iter()
                .map(|s| *s.last().unwrap())
                .collect();
            let nearest = |i: usize| {
                let others = tips.iter().enumerate().filter(|(j, _)| *j != i);
                let far = others.map(|(_, p)| p.distance(tips[i]));
                far.fold(f32::INFINITY, f32::min)
            };
            (0..200).map(|i| nearest(i * 24 + 5)).sum::<f32>() / 200.
        };
        let (apart, together) = (spread(0.), spread(1.));
        assert!(together < 0.4 * apart, "{together} {apart}");
    }

    #[test]
    fn hair_goes_along_with_its_object() {
        let mut piece = ball();
        let shift = Vec3::new(0.5, 0.2, 0.);
        piece.moves = vec![render::Move {
            transform: Affine3A::from_translation(shift),
            ..default()
        }];
        let hair = Hair {
            count: 50,
            curl: 0.7,
            ..default()
        };
        let mesh = grow(&piece, &hair).unwrap();
        let (now, then) = (&mesh.positions, &mesh.moves[0].positions);
        assert_eq!((now.len(), then.len()), (50 * 24, 50 * 24));
        for (a, b) in now.iter().zip(then) {
            assert!((Vec3::from(*a) + shift).abs_diff_eq(Vec3::from(*b), 1e-4));
        }
    }
}
