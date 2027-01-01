//! Lighting as plain data, for a tracer that cannot call back while it works. All colors
//! are linear Rec.709.
use super::{Light, Lights, Vec2, Vec3};
use glam::{Mat3, Vec4};
use std::f32::consts::{FRAC_PI_4, PI};
use std::sync::Arc;

/// Rows run from the top to the bottom.
#[derive(Clone, Debug)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub repeats: bool,
}

#[derive(Clone, Debug)]
pub enum Pixels {
    Linear(Vec<Vec3>),
    /// The same in all colors.
    Gray(Arc<Vec<f32>>),
    /// Straight RGBA with linear alpha.
    Bytes {
        rgba: Vec<u8>,
        srgb: bool,
    },
    /// Linear, with alpha.
    Extended(Vec<Vec4>),
}

#[derive(Clone, Copy, Debug)]
pub enum LampShape {
    /// Infinitely far in this direction.
    Directional {
        toward: Vec3,
    },
    Point {
        at: Vec3,
    },
    /// Shines to one side, where the cross product of its edges points.
    Rectangle {
        center: Vec3,
        u: Vec3,
        v: Vec3,
    },
    /// Between the ends of two diameters.
    Disk {
        center: Vec3,
        u: Vec3,
        v: Vec3,
    },
    /// A disk that always faces the point it lights.
    Ball {
        center: Vec3,
        radius: f32,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Cone {
    /// Where the light goes.
    pub direction: Vec3,
    pub cos_inner: f32,
    pub cos_outer: f32,
    /// The fade between both is the square of the distance instead of a smooth step.
    pub squared: bool,
}

#[derive(Clone, Debug)]
pub enum Slide {
    /// Two layers of a water net, which have moved this far.
    Water {
        net: Picture,
        first: Vec2,
        second: Vec2,
        sway: f32,
    },
    Picture {
        /// Dark beyond its edge unless it repeats.
        picture: Picture,
        moved: Vec2,
    },
}

/// A picture that a lamp throws.
#[derive(Clone, Debug)]
pub struct Projection {
    /// Across, down and depth of a place in the world.
    pub rows: [Vec4; 3],
    pub slide: Slide,
    pub strength: f32,
}

#[derive(Clone, Debug)]
pub struct Lamp {
    pub shape: LampShape,
    /// Irradiance at a distance of one from the middle of a lamp that faces the point. For
    /// a directional one, irradiance.
    pub energy: Vec3,
    pub cone: Option<Cone>,
    pub projection: Option<Projection>,
    pub shadows: bool,
    /// What haze shows of a directional lamp.
    pub glow: Vec3,
}

/// Light from all around.
#[derive(Clone, Debug)]
pub struct Surroundings {
    /// The middle of a row looks along -Z, and columns turn to the right.
    pub panorama: Picture,
    /// From the world to the panorama.
    pub turn: Mat3,
    pub tint: f32,
    /// What the camera sees instead.
    pub background: Option<Vec3>,
    /// How soft the camera sees it.
    pub blur: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Haze {
    pub extinction: Vec3,
    pub start: f32,
    pub color: Vec3,
    /// The color is the light itself instead of a filter for that of the surroundings.
    pub own: bool,
    pub scattering: f32,
}

/// A triangle that only the camera sees.
#[derive(Clone, Debug)]
pub struct CanvasFace {
    pub corners: [Vec3; 3],
    pub uvs: [Vec2; 3],
    /// Index of the canvas. A ray meets each of them once.
    pub canvas: u32,
    pub picture: Option<usize>,
    /// Premultiplied.
    pub color: Vec4,
}

#[derive(Clone, Debug)]
pub struct LightTable {
    pub lamps: Vec<Lamp>,
    pub surroundings: Surroundings,
    pub haze: Option<Haze>,
    pub canvases: Vec<CanvasFace>,
    pub canvas_pictures: Vec<Picture>,
    pub unit: f32,
    pub exposure_unit: f32,
}

impl Picture {
    pub fn plain(color: Vec3) -> Self {
        Self {
            width: 1,
            height: 1,
            pixels: Pixels::Linear(vec![color]),
            repeats: false,
        }
    }
}

impl Surroundings {
    pub fn plain(color: Vec3) -> Self {
        Self {
            panorama: Picture::plain(color),
            turn: Mat3::IDENTITY,
            tint: 1.,
            background: None,
            blur: 0.,
        }
    }
}

impl Lights {
    pub(super) fn plain_table(&self) -> Result<LightTable, String> {
        Ok(LightTable {
            lamps: self
                .sources
                .iter()
                .map(|light| lamp(*light))
                .collect::<Result<_, _>>()?,
            surroundings: Surroundings::plain(self.environment.into()),
            haze: None,
            canvases: Vec::new(),
            canvas_pictures: Vec::new(),
            unit: 1.,
            exposure_unit: 1.,
        })
    }
}

fn lamp(light: Light) -> Result<Lamp, String> {
    let unit = |v: [f32; 3]| Vec3::from(v).normalize_or_zero();
    let mut cone = None;
    let (shape, color, energy, shadows) = match light {
        #[cfg(not(target_arch = "wasm32"))]
        Light::MaterialX { .. } => {
            return Err("The GPU does not trace MaterialX lights yet. Choose the CPU.".into());
        }
        Light::Point {
            position,
            color,
            intensity,
            shadows,
        } => {
            let at = position.into();
            (
                LampShape::Point { at },
                color,
                intensity / (4. * PI),
                shadows,
            )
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
            cone = Some(Cone {
                direction: unit(direction),
                cos_inner: inner_angle.cos(),
                cos_outer: outer_angle.cos(),
                squared: false,
            });
            let at = position.into();
            (LampShape::Point { at }, color, intensity, shadows)
        }
        Light::Rectangle {
            center,
            axis_u,
            axis_v,
            color,
            intensity,
            shadows,
        } => {
            let (u, v) = (Vec3::from(axis_u), Vec3::from(axis_v));
            let center = center.into();
            let shape = LampShape::Rectangle { center, u, v };
            (shape, color, intensity * u.cross(v).length(), shadows)
        }
        Light::Disk {
            center,
            axis_u,
            axis_v,
            color,
            intensity,
            shadows,
        } => {
            let (u, v) = (Vec3::from(axis_u), Vec3::from(axis_v));
            let area = u.cross(v).length() * FRAC_PI_4;
            let center = center.into();
            let shape = LampShape::Disk { center, u, v };
            (shape, color, intensity * area, shadows)
        }
        Light::Directional {
            direction,
            color,
            intensity,
            shadows,
        } => {
            let toward = unit(direction);
            (LampShape::Directional { toward }, color, intensity, shadows)
        }
    };
    Ok(Lamp {
        shape,
        energy: Vec3::from(color) * energy,
        cone,
        projection: None,
        shadows,
        glow: Vec3::ZERO,
    })
}
