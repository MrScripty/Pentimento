//! Uniform sampling of flat, one-sided emitters. U and V are the full
//! diameter vectors. Their cross product points out of the emitting face.
use super::{Light, LightSample, Vec2, Vec3};
use std::f32::consts::{FRAC_PI_4, TAU};

pub(super) struct Area {
    center: Vec3,
    u: Vec3,
    v: Vec3,
    normal: Vec3,
    area: f32,
    disk: bool,
    radiance: Vec3,
    shadows: bool,
}

impl Light {
    pub(super) fn area(self) -> Option<Area> {
        let disk = matches!(self, Self::Disk { .. });
        let (center, u, v, color, intensity, shadows) = match self {
            Self::Disk {
                center,
                axis_u,
                axis_v,
                color,
                intensity,
                shadows,
            }
            | Self::Rectangle {
                center,
                axis_u,
                axis_v,
                color,
                intensity,
                shadows,
            } => (
                Vec3::from(center),
                Vec3::from(axis_u),
                Vec3::from(axis_v),
                Vec3::from(color),
                intensity,
                shadows,
            ),
            _ => return None,
        };
        let cross = u.cross(v);
        let normal = cross.try_normalize()?;
        let area = cross.length() * if disk { FRAC_PI_4 } else { 1. };
        if !center.is_finite()
            || !area.is_finite()
            || area <= 0.
            || !(center.abs() + 0.5 * (u.abs() + v.abs())).is_finite()
        {
            return None;
        }
        Some(Area {
            center,
            u,
            v,
            normal,
            area,
            disk,
            radiance: color * intensity,
            shadows,
        })
    }
}

impl Area {
    pub(super) fn sample(&self, at: Vec3, jitter: Vec2) -> Option<LightSample> {
        let uv = if self.disk {
            let (s, c) = (TAU * jitter.y).sin_cos();
            Vec2::new(c, s) * (0.5 * jitter.x.sqrt())
        } else {
            jitter - Vec2::splat(0.5)
        };
        let offset = (self.center - at) + self.u * uv.x + self.v * uv.y;
        self.connection(offset.try_normalize()?, offset.length())
    }

    pub(super) fn along(&self, at: Vec3, dir: Vec3) -> Option<LightSample> {
        let dir = dir.try_normalize()?;
        let cosine = -self.normal.dot(dir);
        if cosine <= 0. {
            return None;
        }
        let base = at - self.center;
        let distance = base.dot(self.normal) / cosine;
        let p = base + dir * distance;
        // The dual basis also handles nonorthogonal axes.
        let inv = 1. / self.u.cross(self.v).dot(self.normal);
        let uv = Vec2::new(
            p.cross(self.v).dot(self.normal),
            self.u.cross(p).dot(self.normal),
        ) * inv;
        if !uv.is_finite()
            || if self.disk {
                uv.length_squared() > 0.25
            } else {
                uv.abs().max_element() > 0.5
            }
        {
            return None;
        }
        self.connection(dir, distance)
    }

    pub(super) fn density(&self, dir: Vec3, distance: f32) -> f32 {
        let cosine = -self.normal.dot(dir);
        if distance <= 0. || cosine <= 0. {
            return 0.;
        }
        let pdf = distance * distance / (self.area * cosine);
        if pdf.is_finite() { pdf } else { 0. }
    }

    fn connection(&self, dir: Vec3, distance: f32) -> Option<LightSample> {
        let pdf = self.density(dir, distance);
        if pdf <= 0. {
            return None;
        }
        let irradiance = self.radiance / pdf;
        irradiance.is_finite().then_some(LightSample {
            direction: dir,
            distance,
            irradiance,
            shadows: self.shadows,
        })
    }
}
