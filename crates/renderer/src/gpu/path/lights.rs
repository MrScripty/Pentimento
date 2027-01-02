//! Lamps, surroundings and haze as the shader reads them, in the layouts of lights.wgsl.
use super::images::{Pages, picture};
use super::*;
use crate::environment::EnvironmentSampler;
use table::{LampShape, LightTable, Slide};

const SHADOWS: u32 = 1;
const CONE: u32 = 2;
const SQUARED: u32 = 4;
const WATER: u32 = 8;
const PICTURE: u32 = 16;
const REPEATED: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Lamp {
    place: [f32; 3],
    kind: u32,
    energy: [f32; 3],
    flags: u32,
    axis_u: [f32; 3],
    radius: f32,
    axis_v: [f32; 3],
    area: f32,
    normal: [f32; 3],
    cos_inner: f32,
    glow: [f32; 3],
    cos_outer: f32,
    rows: [[f32; 4]; 3],
    drift: [f32; 4],
    image: u32,
    strength: f32,
    sway: f32,
    padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Canvas {
    corners: [[f32; 4]; 3],
    color: [f32; 4],
    uv_ab: [f32; 4],
    uv_c: [f32; 2],
    image: u32,
    canvas: u32,
}

/// Light on its way to the device.
pub(super) struct Packed {
    pub lamps: Vec<Lamp>,
    pub canvases: Vec<Canvas>,
    pub tables: Vec<[f32; 2]>,
    pub sky_image: u32,
    pub sky_active: bool,
}

/// Pictures of the light follow the `known` ones of the materials.
pub(super) fn pack(
    table: &LightTable,
    sampler: &EnvironmentSampler,
    known: u32,
    pages: &mut Pages,
) -> Result<Packed, String> {
    let next = |pages: &Pages| known + pages.images.len() as u32;
    let sky_image = next(pages);
    let around = &table.surroundings;
    picture(pages, &around.panorama)?;
    let mut lamps = reserve(table.lamps.len())?;
    for lamp in &table.lamps {
        let mut out = shape(lamp);
        if let Some(cone) = &lamp.cone {
            out.flags |= CONE | (u32::from(cone.squared) * SQUARED);
            out.normal = cone.direction.to_array();
            (out.cos_inner, out.cos_outer) = (cone.cos_inner, cone.cos_outer);
        }
        if let Some(projection) = &lamp.projection {
            out.rows = projection.rows.map(|r| r.to_array());
            out.strength = projection.strength;
            out.image = next(pages);
            match &projection.slide {
                Slide::Water {
                    net,
                    first,
                    second,
                    sway,
                } => {
                    out.flags |= WATER;
                    out.drift = [first.x, first.y, second.x, second.y];
                    out.sway = *sway;
                    picture(pages, net)?;
                }
                Slide::Picture {
                    picture: slide,
                    moved,
                } => {
                    out.flags |= PICTURE | (u32::from(slide.repeats) * REPEATED);
                    out.drift = [moved.x, moved.y, 0., 0.];
                    picture(pages, slide)?;
                }
            }
        }
        lamps.push(out);
    }
    let first_canvas = next(pages);
    for canvas in &table.canvas_pictures {
        picture(pages, canvas)?;
    }
    let canvases = table.canvases.iter().map(|face| {
        let [a, b, c] = face.uvs;
        Canvas {
            corners: face.corners.map(|p| p.extend(0.).to_array()),
            color: face.color.to_array(),
            uv_ab: [a.x, a.y, b.x, b.y],
            uv_c: c.to_array(),
            image: face
                .picture
                .map_or(scene::NONE, |i| first_canvas + i as u32),
            canvas: face.canvas,
        }
    });
    let mut tables = crate::bsdf::energy_tables();
    assert_eq!(tables.len(), SKY, "lights.wgsl looks for the sky there");
    tables.extend(sampler.cells());
    Ok(Packed {
        canvases: canvases.collect(),
        lamps,
        tables,
        sky_image,
        sky_active: around.tint != 0. && !is_black(&around.panorama),
    })
}

/// Where the table of the sky begins, as in lights.wgsl.
const SKY: usize = 48288;

fn is_black(picture: &table::Picture) -> bool {
    matches!(&picture.pixels, table::Pixels::Linear(v) if v.iter().all(|p| *p == Vec3::ZERO))
}

fn shape(lamp: &table::Lamp) -> Lamp {
    let (mut u, mut v, mut normal) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
    let (mut radius, mut area) = (0., 0.);
    let mut flat = |edges: [Vec3; 2], fill: f32| {
        [u, v] = edges;
        let across = u.cross(v);
        area = across.length() * fill;
        normal = across.normalize_or_zero();
    };
    let (kind, place) = match lamp.shape {
        LampShape::Directional { toward } => (0, toward),
        LampShape::Point { at } => (1, at),
        LampShape::Rectangle { center, u, v } => {
            flat([u, v], 1.);
            (2, center)
        }
        LampShape::Disk { center, u, v } => {
            flat([u, v], std::f32::consts::FRAC_PI_4);
            (3, center)
        }
        LampShape::Ball { center, radius: r } => {
            (radius, area) = (r, PI * r * r);
            (4, center)
        }
    };
    Lamp {
        place: place.to_array(),
        kind,
        energy: lamp.energy.to_array(),
        flags: u32::from(lamp.shadows) * SHADOWS,
        axis_u: u.to_array(),
        radius,
        axis_v: v.to_array(),
        area,
        normal: normal.to_array(),
        glow: lamp.glow.to_array(),
        ..Lamp::zeroed()
    }
}
