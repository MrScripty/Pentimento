//! Light that enters a surface, spreads below it and comes out elsewhere, as in skin.
//!
//! The viewport uses the same distances. After Christensen and Burley 2015, "Approximate
//! Reflectance Profiles for Efficient Subsurface Scattering". A ray through the object
//! near a point finds the place where the light entered (King et al. 2013, "BSSRDF
//! Importance Sampling"), so it neither jumps gaps nor passes thick parts.
use super::*;

/// Less than this is left to ordinary light.
const LEAST: f32 = 0.0625;
/// Four fifths of the light come out within the reach.
const WIDTH: f32 = 0.25;
/// The share of light whose places are looked for. The rest lies very far away.
const WHOLE: f32 = 0.998;
/// Surfaces that one ray may meet within the reach.
const MEETINGS: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Below {
    /// The part of the light that spreads.
    pub share: f32,
    /// How far each colour goes, for a width of one of the profile.
    width: Vec3,
    /// How much light that entered on the far side of a thin part shows.
    glow: f32,
}

pub(super) struct Entry {
    pub position: Vec3,
    pub normal: Vec3,
    pub keep: Vec3,
}

impl Below {
    /// Reach in metres.
    pub(super) fn new(share: f32, reach: Vec3, glow: f32) -> Option<Self> {
        let share = ((share - LEAST) / (1. - LEAST)).clamp(0., 1.);
        (share > 0. && reach.max_element() > 1e-6).then(|| Self {
            share,
            width: (reach * WIDTH).max(Vec3::splat(1e-7)),
            glow,
        })
    }
}

/// Light that comes out at a distance, per area.
fn coming_out(distance: f32, width: Vec3) -> Vec3 {
    let falling = (-distance / (3. * width)).exp();
    falling * (1. + falling * falling) / (8. * PI * width * distance.max(1e-9))
}

/// The distance within which a share of the light comes out, for a width of one. After
/// Golubev 2019, "Sampling Burley's Normalized Diffusion Profiles".
fn distance_of(share: f32) -> f32 {
    let left = 1. - share;
    let g = 1. + 4. * left * (2. * left + (1. + 4. * left * left).sqrt());
    let root = g.powf(-1. / 3.);
    3. * ((1. + g * root * root + root) / (4. * left)).ln()
}

impl Below {
    /// With the width of the profile for each color. Light from the far side of thin parts
    /// shows as much as any other.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn spread(share: f32, width: Vec3) -> Option<Self> {
        (share > 0. && width.max_element() > 1e-7).then(|| Self {
            share,
            width: width.max(Vec3::splat(1e-7)),
            glow: 1.,
        })
    }
}

impl Studio {
    /// Where light that leaves at a point entered, or nothing if it is lost.
    pub(super) fn entry(&self, hit: &Hit, below: &Below, random: &mut Random) -> Option<Entry> {
        let (side, other) = hit.normal.any_orthonormal_pair();
        // Rays along the surface find what stands steeply beside the point.
        let axes = [(hit.normal, 0.5), (side, 0.25), (other, 0.25)];
        let pick = random.next();
        let axis = match pick {
            p if p < 0.5 => 0,
            p if p < 0.75 => 1,
            _ => 2,
        };
        let along = axes[axis].0;
        let (a, b) = (axes[(axis + 1) % 3].0, axes[(axis + 2) % 3].0);
        let color = ((random.next() * 3.) as usize).min(2);
        let distance = distance_of(random.next() * WHOLE) * below.width[color];
        let farthest = distance_of(WHOLE) * below.width[color];
        let (sine, cosine) = (TAU * random.next()).sin_cos();
        let half = (farthest * farthest - distance * distance).max(0.).sqrt();
        let start = hit.position + (a * cosine + b * sine) * distance + along * half;

        // Any of the surfaces on the way may be the one. Each gets the same chance.
        let object = &self.objects[hit.object as usize];
        let (mut found, mut count) = (None, 0);
        let (mut from, mut left) = (start, 2. * half);
        for _ in 0..MEETINGS {
            let sides = painting::FaceSides::Both;
            let next = (object.surface).raycast_at(from, -along, left, sides, hit.moment);
            let Some(next) = next else {
                break;
            };
            count += 1;
            if random.next() * count as f32 <= 1. {
                found = Some(next.point);
            }
            let step = next.t + 1e-5 * next.point.position.abs().max_element().max(1.);
            from -= along * step;
            left -= step;
            if left <= 0. {
                break;
            }
        }
        let point = found?;
        let corners = object.surface.face_positions_at(point.face, hit.moment);
        let flat = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
        let normal = object.normal(&point, hit.moment)?;
        let flat = flat.try_normalize()?;
        let flat = flat * flat.dot(normal).signum();
        // An object may be seen from inside.
        let normal = if hit.entering { normal } else { -normal };

        let offset = point.position - hit.position;
        let mut chance = 0.;
        for (axis, share) in axes {
            let apart = (offset - axis * offset.dot(axis)).length();
            // The farther a colour goes, the longer the rays that look for it.
            let colors = [0, 1, 2].map(|c| {
                let width = below.width[c];
                let reaches = offset.length() <= distance_of(WHOLE) * width;
                let light = coming_out(apart, Vec3::splat(width)).x / WHOLE;
                if reaches { light } else { 0. }
            });
            chance += share * colors.iter().sum::<f32>() / 3. * flat.dot(axis).abs();
        }
        if chance <= 0. {
            return None;
        }
        let mut keep = coming_out(offset.length(), below.width) * count as f32 / chance;
        if normal.dot(hit.normal) <= 0. {
            keep *= below.glow;
        }
        Some(Entry {
            position: point.position,
            normal,
            keep,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_light_comes_out_and_most_of_it_within_the_reach() {
        let steps = 200_000;
        let (mut whole, mut near) = (0., 0.);
        for i in 0..steps {
            let r = (i as f64 + 0.5) * 60. / steps as f64;
            let ring = r * std::f64::consts::TAU * 60. / steps as f64;
            let light = coming_out(r as f32, Vec3::ONE).x as f64 * ring;
            whole += light;
            near += if r < 1. / WIDTH as f64 { light } else { 0. };
        }
        assert!((whole - 1.).abs() < 1e-3, "{whole}");
        assert!((near - 0.8).abs() < 0.03, "{near}");
        for share in [0.1f32, 0.5, 0.9] {
            let r = distance_of(share);
            let within = 1. - 0.25 * (-r).exp() - 0.75 * (-r / 3.).exp();
            assert!((within - share).abs() < 1e-3, "{share}: {within}");
        }
    }
}
