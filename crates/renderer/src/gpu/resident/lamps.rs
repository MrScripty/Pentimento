//! Host packing for the standalone analytic emitters. The scene validates
//! directions, dimensions and intensities before device preparation.
use super::*;
use glam::Mat3;
use std::f32::consts::FRAC_PI_4;

// Shared with lamps.wgsl. Rectangles and disks use their full diameter axes.
const DIRECTIONAL: u32 = 0;
const POINT: u32 = 1;
const SPOT: u32 = 2;
const RECTANGLE: u32 = 3;
const DISK: u32 = 4;

pub(super) const UNSUPPORTED: &str =
    "Resident GPU tracing does not support MaterialX light shaders";

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Lamp {
    vector: [f32; 3],
    kind: u32,
    energy: [f32; 3],
    shadows: u32,
    normal: [f32; 3],
    area: f32,
    axis_u: [f32; 3],
    cos_inner: f32,
    axis_v: [f32; 3],
    cos_outer: f32,
}

impl Lamp {
    pub(super) fn new(light: Light, to_working: Mat3) -> Result<Self, String> {
        let mut lamp = Self::zeroed();
        let (color, intensity, shadows) = match light {
            Light::Directional {
                direction,
                color,
                intensity,
                shadows,
            } => {
                lamp.kind = DIRECTIONAL;
                lamp.vector = Vec3::from(direction).normalize().to_array();
                (color, intensity, shadows)
            }
            Light::Point {
                position,
                color,
                intensity,
                shadows,
            } => {
                lamp.kind = POINT;
                lamp.vector = position;
                (color, intensity, shadows)
            }
            Light::Spot {
                position,
                direction,
                inner_angle,
                outer_angle,
                color,
                intensity,
                shadows,
            } => {
                lamp.kind = SPOT;
                lamp.vector = position;
                lamp.normal = Vec3::from(direction).normalize().to_array();
                lamp.cos_inner = inner_angle.cos();
                lamp.cos_outer = outer_angle.cos();
                (color, intensity, shadows)
            }
            Light::Rectangle {
                center,
                axis_u,
                axis_v,
                color,
                intensity,
                shadows,
            }
            | Light::Disk {
                center,
                axis_u,
                axis_v,
                color,
                intensity,
                shadows,
            } => {
                let disk = matches!(light, Light::Disk { .. });
                lamp.kind = if disk { DISK } else { RECTANGLE };
                lamp.vector = center;
                lamp.axis_u = axis_u;
                lamp.axis_v = axis_v;
                let cross = Vec3::from(axis_u).cross(Vec3::from(axis_v));
                lamp.normal = cross
                    .try_normalize()
                    .ok_or("Invalid resident area light")?
                    .to_array();
                lamp.area = cross.length() * if disk { FRAC_PI_4 } else { 1. };
                (color, intensity, shadows)
            }
            Light::MaterialX { .. } => return Err(UNSUPPORTED.into()),
        };
        let energy = to_working * (Vec3::from(color) * intensity);
        if !energy.is_finite() {
            return Err("Non-finite resident GPU light".into());
        }
        lamp.energy = energy.to_array();
        lamp.shadows = u32::from(shadows);
        Ok(lamp)
    }

    // A GGX vertex makes a second connection to area lights by sampling
    // visible normals. Each shadow ray may cross multiple glass surfaces.
    pub(super) fn extra_steps(self, model: Model, glass_faces: u32) -> u32 {
        let extra = u32::from(model == Model::Ggx && self.area > 0.);
        extra + (1 + extra) * self.shadows * glass_faces
    }
}
