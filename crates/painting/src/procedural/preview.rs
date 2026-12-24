//! Small pictures of materials and nodes on a sample object.
//!
//! The sample is a turned ball on a foot. Its groove, rims and hidden corners give
//! every mask something to find. It is an ordinary surface to the programs, so a
//! picture shows exactly what an object would get.

use glam::{Mat3, Vec2, Vec3};
use std::f32::consts::{PI, TAU};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use super::inputs::{Placement, SurfaceInputs, Texels};
use super::program::Program;
use super::run::{Filled, Painted};
use crate::pixel_filter::encode;
use crate::surface_mesh::{FaceSides, SurfaceMesh};

/// Points across one pixel, for smooth outlines.
const FINER: u32 = 2;

pub struct Preview {
    pixels: u32,
    inputs: SurfaceInputs,
    /// Number of the surface point seen at each fine pixel.
    seen: Vec<Option<u32>>,
    eye: Vec3,
}

/// Outline of the sample from top to bottom: distance from its axis, and height.
fn outline() -> Vec<Vec2> {
    let ball = |polar: f32, radius: f32| Vec2::new(polar.sin(), polar.cos()) * radius;
    let mut points = Vec::new();
    let (groove, end) = (PI * 0.60, PI * 0.66);
    points.extend((0..=22).map(|i| ball(groove * i as f32 / 22.0, 1.0)));
    points.extend((0..=3).map(|i| ball(groove + (end - groove) * i as f32 / 3.0, 0.93)));
    points.extend((0..=5).map(|i| ball(end + (PI * 0.80 - end) * i as f32 / 5.0, 1.0)));
    points.extend([
        Vec2::new(0.50, -0.84),
        Vec2::new(0.50, -0.94),
        Vec2::new(0.78, -0.94),
        Vec2::new(0.82, -0.98),
        Vec2::new(0.82, -1.08),
        Vec2::new(0.0, -1.08),
    ]);
    points
}

fn sample() -> Arc<SurfaceMesh> {
    static SAMPLE: OnceLock<Arc<SurfaceMesh>> = OnceLock::new();
    let make = || {
        const SECTORS: u32 = 72;
        let outline = outline();
        let mut along = vec![0.0f32];
        for w in outline.windows(2) {
            along.push(along[along.len() - 1] + w[0].distance(w[1]));
        }
        let whole = along[along.len() - 1];
        let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
        for (p, v) in outline.iter().zip(&along) {
            for s in 0..=SECTORS {
                // The last column closes the ring exactly.
                let turn = Vec2::from_angle(TAU * (s % SECTORS) as f32 / SECTORS as f32);
                positions.push([p.x * turn.x, p.y, -p.x * turn.y]);
                uvs.push([s as f32 / SECTORS as f32, v / whole]);
            }
        }
        for row in 0..outline.len() as u32 - 1 {
            for s in 0..SECTORS {
                let a = row * (SECTORS + 1) + s;
                let b = a + SECTORS + 1;
                if outline[row as usize].x > 1.0e-4 {
                    indices.extend([a, b, a + 1]);
                }
                if outline[row as usize + 1].x > 1.0e-4 {
                    indices.extend([a + 1, b, b + 1]);
                }
            }
        }
        let mesh = SurfaceMesh::new(&positions, &uvs, indices.into_iter());
        Arc::new(mesh.expect("the sample is a valid mesh"))
    };
    SAMPLE.get_or_init(make).clone()
}

impl Preview {
    /// A square picture `pixels` wide of a sample as large as the object that the
    /// material is meant for. `radius` is in metres.
    pub fn new(pixels: u32, radius: f32) -> Self {
        let mesh = sample();
        let width = pixels.clamp(8, 1024) * FINER;
        let eye = Vec3::new(1.3, 1.5, 4.6);
        let middle = Vec3::new(0.0, -0.06, 0.0);
        let ahead = (middle - eye).normalize();
        let right = ahead.cross(Vec3::Y).normalize();
        let up = right.cross(ahead);
        let half = 1.16 / (middle - eye).length();
        let radius = if radius.is_finite() {
            radius.clamp(0.01, 1000.0)
        } else {
            0.5
        };
        let look: Vec<Option<(u32, Vec3, f32)>> = (0..width * width)
            .map(|i| {
                let at = Vec2::new((i % width) as f32 + 0.5, (i / width) as f32 + 0.5);
                let at = at / width as f32 * 2.0 - 1.0;
                let d = (ahead + (right * at.x - up * at.y) * half).normalize();
                let hit = mesh.raycast(eye, d, f32::INFINITY, FaceSides::Front)?;
                let p = mesh.face_positions(hit.point.face);
                let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
                let pixel = hit.t * half * 2.0 / width as f32 * radius;
                let size = pixel / n.dot(-d).abs().max(0.2).sqrt();
                Some((hit.point.face, hit.point.barycentric, size))
            })
            .collect();
        let mut count = 0;
        let seen = look
            .iter()
            .map(|l| {
                l.as_ref().map(|_| {
                    count += 1;
                    count - 1
                })
            })
            .collect();
        let placement = Placement {
            linear: Mat3::from_diagonal(Vec3::splat(radius)),
            ..Placement::default()
        };
        Self {
            pixels: width / FINER,
            inputs: SurfaceInputs::new(mesh, Texels::of_picture(width, &look), placement),
            seen,
            eye: eye * radius,
        }
    }

    /// Side of the picture in pixels.
    pub fn pixels(&self) -> u32 {
        self.pixels
    }

    /// The material under studio light, as sRGB with straight alpha.
    pub fn material(&self, program: &Program) -> Vec<u8> {
        self.picture(program, true)
    }

    /// The plain colours or values of a program, only slightly shaded.
    pub fn plain(&self, program: &Program) -> Vec<u8> {
        self.picture(program, false)
    }

    fn picture(&self, program: &Program, lit: bool) -> Vec<u8> {
        let stop = AtomicBool::new(false);
        let filled = program.run(&self.inputs, Painted::default(), &stop);
        let filled = filled.expect("nothing stops a preview");
        let width = self.pixels * FINER;
        let colors: Vec<Option<Vec3>> = (0..self.seen.len())
            .map(|i| {
                self.seen[i].map(|point| {
                    if lit {
                        self.shade(&filled, i, point as usize)
                    } else {
                        self.show(&filled, i, point as usize)
                    }
                })
            })
            .collect();
        let mut out = Vec::with_capacity((self.pixels * self.pixels * 4) as usize);
        for y in 0..self.pixels {
            for x in 0..self.pixels {
                let (mut sum, mut count) = (Vec3::ZERO, 0.0);
                for fine in 0..FINER * FINER {
                    let (fx, fy) = (x * FINER + fine % FINER, y * FINER + fine / FINER);
                    if let Some(c) = colors[(fy * width + fx) as usize] {
                        sum += c;
                        count += 1.0;
                    }
                }
                let c = if count > 0.0 { sum / count } else { Vec3::ZERO };
                let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                out.extend(c.to_array().map(|v| byte(encode(v))));
                out.push(byte(count / (FINER * FINER) as f32));
            }
        }
        out
    }

    fn show(&self, filled: &Filled, pixel: usize, point: usize) -> Vec3 {
        let color = match (&filled.color, &filled.mask) {
            (Some(color), _) => Vec3::from(color[pixel]),
            (None, Some(mask)) => Vec3::splat(mask[pixel]),
            _ => Vec3::splat(0.5),
        };
        let view = (self.eye - self.inputs.position(point)).normalize();
        let round = self.inputs.normal(point).dot(view).max(0.0);
        color.clamp(Vec3::ZERO, Vec3::ONE) * (0.55 + 0.45 * round)
    }

    /// Normal with the relief of the material on it.
    fn relief(&self, filled: &Filled, pixel: usize, point: usize) -> Vec3 {
        let n = self.inputs.normal(point);
        let Some(relief) = &filled.relief else {
            return n;
        };
        let width = (self.pixels * FINER) as usize;
        let at = self.inputs.position(point);
        // Difference to the next pixel, or to the one before at an edge.
        let toward = |step: usize, inside: bool| {
            let sides = [(pixel + step, 1.0), (pixel.wrapping_sub(step), -1.0)];
            sides.into_iter().find_map(|(other, sign)| {
                let next = (*self.seen.get(other)?)? as usize;
                let along = (self.inputs.position(next) - at) * sign;
                let near = along.length() < self.inputs.footprint(point) * 6.0;
                let rise = (relief[other] - relief[pixel]) * sign;
                (inside && near).then_some((along, rise))
            })
        };
        let x = pixel % width;
        let (Some((dx, rise_x)), Some((dy, rise_y))) =
            (toward(1, x > 0 && x + 1 < width), toward(width, true))
        else {
            return n;
        };
        let (r1, r2) = (dy.cross(n), n.cross(dx));
        let volume = dx.dot(r1);
        if volume.abs() < 1.0e-12 {
            return n;
        }
        let slope = (r1 * rise_x + r2 * rise_y) / volume;
        // Steeper relief than this only looks broken in a small picture.
        (n - slope.clamp_length_max(1.8)).normalize()
    }

    fn shade(&self, filled: &Filled, pixel: usize, point: usize) -> Vec3 {
        let read =
            |channel: &Option<Vec<f32>>, other: f32| channel.as_ref().map_or(other, |c| c[pixel]);
        // Under the material is a plain dark primer.
        let mask = read(&filled.mask, 1.0);
        let color = filled
            .color
            .as_ref()
            .map_or(Vec3::splat(0.5), |c| Vec3::from(c[pixel]));
        let color = Vec3::splat(0.05).lerp(color, mask);
        let rough = 0.6 + (read(&filled.roughness, 0.5) - 0.6) * mask;
        let metal = read(&filled.metallic, 0.0) * mask;
        let n = self.relief(filled, pixel, point);
        let view = (self.eye - self.inputs.position(point)).normalize();
        studio(n, view, color, rough.clamp(0.04, 1.0), metal)
    }
}

/// Light of a small photo studio on one point.
fn studio(n: Vec3, view: Vec3, color: Vec3, rough: f32, metal: f32) -> Vec3 {
    let facing = n.dot(view).max(0.02);
    let shine = Vec3::splat(0.04).lerp(color, metal);
    let body = color * (1.0 - metal) / PI;
    let alpha = rough * rough;
    let fresnel = |cos: f32| shine + (1.0 - shine) * (1.0 - cos).clamp(0.0, 1.0).powi(5);
    let mut sum = Vec3::ZERO;
    for (to, light) in [
        (Vec3::new(-0.55, 0.75, 0.6), Vec3::new(3.4, 3.3, 3.1)),
        (Vec3::new(0.9, 0.25, 0.35), Vec3::new(0.8, 0.9, 1.1)),
    ] {
        let to = to.normalize();
        let catches = n.dot(to);
        if catches <= 0.0 {
            continue;
        }
        let half = (to + view).normalize();
        let peak = n.dot(half).max(0.0);
        let a2 = alpha * alpha;
        let spread = a2 / (PI * (peak * peak * (a2 - 1.0) + 1.0).powi(2)).max(1.0e-6);
        let k = (rough + 1.0).powi(2) / 8.0;
        let hidden = |c: f32| c * (1.0 - k) + k;
        let gloss = spread / (4.0 * hidden(catches) * hidden(facing));
        let edge = fresnel(half.dot(view));
        sum += (body * (1.0 - edge) + edge * gloss.min(40.0)) * light * catches;
    }
    // The room: bright above, dark below, with a soft box that blurs by roughness.
    let room = |d: Vec3, blur: f32| {
        let sky = 0.10 + 0.55 * super::noise::smooth(d.y * 0.5 + 0.5);
        let on_box = d.dot(Vec3::new(-0.35, 0.8, 0.49).normalize());
        let width = 0.06 + 0.5 * blur;
        let lamp = super::noise::smooth((on_box - 0.86 + width * 0.5) / width);
        Vec3::splat(sky) + Vec3::new(1.5, 1.45, 1.4) * (lamp * (1.0 - 0.6 * blur))
    };
    let mirrored = n * (2.0 * n.dot(view)) - view;
    let edge =
        shine + (Vec3::splat((1.0 - rough).max(0.04)).max(shine) - shine) * (1.0 - facing).powi(5);
    sum += body * PI * room(n, 1.0) * 0.7 + edge * room(mirrored, alpha.sqrt()) * 0.8;
    // Bright spots keep some of their color.
    sum / (Vec3::ONE + sum * 0.22)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procedural::catalog::NodeKind;
    use crate::procedural::document::{GraphNode, MaterialGraph};

    #[test]
    fn a_picture_shows_the_sample_in_its_middle_only() {
        let graph = MaterialGraph {
            nodes: vec![GraphNode {
                id: 1,
                kind: NodeKind::Material,
                values: Default::default(),
                at: [0.0; 2],
            }],
            links: Vec::new(),
        };
        let preview = Preview::new(64, 0.5);
        let picture = preview.material(&Program::material(&graph).unwrap());
        assert_eq!(picture.len(), 64 * 64 * 4);
        let pixel = |x: usize, y: usize| &picture[(y * 64 + x) * 4..][..4];
        assert_eq!(pixel(0, 0)[3], 0);
        assert_eq!(pixel(32, 28)[3], 255);
        assert!(pixel(26, 14)[0] > 90, "{:?}", pixel(26, 14));
        // Light comes from above.
        assert!(pixel(28, 14)[0] > pixel(40, 48)[0]);
    }
}
