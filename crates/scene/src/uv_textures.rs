//! Moves the textures of an object to a new UV layout.
//!
//! Imported objects often repeat a texture or use one part of it for several places.
//! Paint needs texels of its own everywhere, so such an object gets a new layout, and
//! its textures are drawn again to fit it.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageSampler};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use painting::{SurfaceAtlas, SurfaceMesh};
use rayon::prelude::*;

/// Smallest and largest edge of redrawn textures. Texels of a repeated texture need
/// more room once every place has its own.
const EDGES: (u32, u32) = (2048, painting::MAX_CANVAS_SIZE);
/// Triangles handled by one task.
const PART: usize = 1024;

fn slots(material: &mut StandardMaterial) -> [&mut Option<Handle<Image>>; 5] {
    [
        &mut material.base_color_texture,
        &mut material.normal_map_texture,
        &mut material.metallic_roughness_texture,
        &mut material.occlusion_texture,
        &mut material.emissive_texture,
    ]
}

pub(crate) fn has_textures(material: &StandardMaterial) -> bool {
    material.depth_map.is_some() || slots(&mut material.clone()).iter().any(|t| t.is_some())
}

/// The size at which the textures of a material are drawn again.
pub(crate) fn size(material: &StandardMaterial, images: &Assets<Image>) -> (u32, u32) {
    let edges = slots(&mut material.clone()).map(|texture| {
        let image = texture.as_ref().and_then(|t| images.get(t));
        image.map_or(0, |i| i.width().max(i.height()))
    });
    let edge = edges.into_iter().max().unwrap_or(0).clamp(EDGES.0, EDGES.1);
    (edge, edge)
}

/// The place in the old layout that a texel of the new one shows.
#[derive(Clone, Copy)]
struct Origin {
    uv: Vec2,
    face: u32,
}

const NOWHERE: Origin = Origin {
    uv: Vec2::ZERO,
    face: u32::MAX,
};

fn origins(old: &SurfaceMesh, new: &SurfaceAtlas) -> Vec<Origin> {
    let faces = old.face_count();
    let found: Vec<Vec<(u32, Origin)>> = (0..faces.div_ceil(PART))
        .into_par_iter()
        .map(|part| {
            let mut found = Vec::new();
            for face in part * PART..faces.min((part + 1) * PART) {
                let face = face as u32;
                let Some(at) = old.face_uvs(face) else {
                    continue;
                };
                new.visit_face(face, |texel, w| {
                    let uv = at[0] * w.x + at[1] * w.y + at[2] * w.z;
                    found.push((texel, Origin { uv, face }));
                });
            }
            found
        })
        .collect();
    let (width, height) = new.dimensions();
    let mut origins = vec![NOWHERE; width as usize * height as usize];
    for (texel, origin) in found.into_iter().flatten() {
        origins[texel as usize] = origin;
    }
    origins
}

/// Directions on a triangle that the two channels of a normal map lean toward.
fn frame(positions: [Vec3; 3], uvs: [Vec2; 3]) -> Option<(Vec3, Vec3)> {
    let (a, b) = (positions[1] - positions[0], positions[2] - positions[0]);
    let (s, t) = (uvs[1] - uvs[0], uvs[2] - uvs[0]);
    let area = s.perp_dot(t);
    let normal = a.cross(b).normalize_or_zero();
    let along = ((a * t.y - b * s.y) * area.signum()).normalize_or_zero();
    // The second direction of a normal map points up in the image, against the rows.
    let across = along.cross(normal) * area.signum();
    (area != 0.0 && along != Vec3::ZERO && normal != Vec3::ZERO).then_some((along, across))
}

/// How the directions of a normal map turn on each triangle, as the first direction
/// and the second one.
fn turns(old: &SurfaceMesh, new: &SurfaceMesh) -> Vec<Mat2> {
    let turn = |face: u32| {
        let positions = old.face_positions(face);
        let before = frame(positions, old.face_uvs(face)?)?;
        let after = frame(positions, new.face_uvs(face)?)?;
        Some(Mat2::from_cols(
            Vec2::new(before.0.dot(after.0), before.0.dot(after.1)),
            Vec2::new(before.1.dot(after.0), before.1.dot(after.1)),
        ))
    };
    (0..old.face_count() as u32)
        .into_par_iter()
        .map(|face| turn(face).unwrap_or(Mat2::IDENTITY))
        .collect()
}

/// A texture between its texels.
struct Sampled<'a> {
    pixels: &'a [u8],
    float: bool,
    width: i64,
    height: i64,
    repeats: bool,
}

impl<'a> Sampled<'a> {
    fn new(image: &'a Image) -> Option<Self> {
        let size = image.texture_descriptor.size;
        let pixels = image.data.as_deref()?;
        let stride = match image.texture_descriptor.format {
            TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb => 4,
            TextureFormat::Rgba16Float => 8,
            _ => return None,
        };
        let usable = pixels.len() == size.width as usize * size.height as usize * stride;
        let repeats = matches!(&image.sampler, ImageSampler::Descriptor(d)
            if d.address_mode_u != ImageAddressMode::ClampToEdge);
        usable.then_some(Self {
            pixels,
            float: stride == 8,
            width: size.width.into(),
            height: size.height.into(),
            repeats,
        })
    }

    fn at(&self, uv: Vec2) -> Vec4 {
        let size = Vec2::new(self.width as f32, self.height as f32);
        // Repeating first keeps the precision of coordinates far away.
        let uv = if self.repeats { uv - uv.floor() } else { uv };
        let place = uv * size - 0.5;
        let part = place - place.floor();
        let place = place.floor().as_i64vec2();
        let place_in = |v: i64, size: i64| match self.repeats {
            true => v.rem_euclid(size),
            false => v.clamp(0, size - 1),
        };
        let texel = |x: i64, y: i64| {
            let (x, y) = (
                place_in(place.x + x, self.width),
                place_in(place.y + y, self.height),
            );
            let i = (y * self.width + x) as usize;
            if self.float {
                Vec4::from_array(crate::paint_pixels::decode(
                    self.pixels.as_chunks::<8>().0[i],
                ))
            } else {
                Vec4::from_array(self.pixels.as_chunks::<4>().0[i].map(f32::from))
            }
        };
        let top = texel(0, 0).lerp(texel(1, 0), part.x);
        let bottom = texel(0, 1).lerp(texel(1, 1), part.x);
        top.lerp(bottom, part.y)
    }
}

/// Draw one texture in the new layout. `empty` fills what no triangle covers.
fn redraw(
    image: &Image,
    origins: &[Origin],
    turns: Option<&[Mat2]>,
    (width, height): (u32, u32),
) -> Option<Image> {
    let old = Sampled::new(image)?;
    let peak = if old.float { 1. } else { 255. };
    let empty = if turns.is_some() {
        Vec4::new(0.5, 0.5, 1., 1.)
    } else {
        Vec4::W
    } * peak;
    let texel = |origin: &Origin| {
        if origin.face == u32::MAX {
            return empty;
        }
        let mut color = old.at(origin.uv);
        if let Some(turns) = turns {
            let mid = peak * 0.5;
            let slope = (color.xy() - mid) / mid;
            let slope = turns[origin.face as usize] * slope;
            (color.x, color.y) = (slope * mid + mid).into();
        }
        color
    };
    let sampled = origins.par_iter().map(texel);
    let pixels = if old.float {
        sampled
            .map(|v| crate::paint_pixels::encode(v.to_array()))
            .collect::<Vec<_>>()
            .into_flattened()
    } else {
        sampled
            .map(|v| v.round().to_array().map(|v| v as u8))
            .collect::<Vec<_>>()
            .into_flattened()
    };
    Some(Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        image.texture_descriptor.format,
        RenderAssetUsages::default(),
    ))
}

/// Draw all textures of a material in the layout of `new`, whose triangles are those
/// of `old`.
pub(crate) fn redraw_all(
    material: &StandardMaterial,
    images: &mut Assets<Image>,
    old: &SurfaceMesh,
    new: &SurfaceAtlas,
) -> Result<StandardMaterial, String> {
    let mut material = material.clone();
    let origins = origins(old, new);
    let turns = material
        .normal_map_texture
        .is_some()
        .then(|| turns(old, new.mesh()));
    let bumpy = material.normal_map_texture.clone();
    let mut drawn = Vec::new();
    for texture in slots(&mut material).into_iter().flatten() {
        let turns = turns
            .as_deref()
            .filter(|_| bumpy.as_ref() == Some(&*texture));
        let image = images
            .get(&*texture)
            .and_then(|image| redraw(image, &origins, turns, new.dimensions()))
            .ok_or("This object's textures cannot be read. Use RGBA8 or linear RGBA16F textures to paint it.")?;
        drawn.push((texture, image));
    }
    // Nothing is replaced unless every texture could be drawn.
    for (texture, image) in drawn {
        *texture = images.add(image);
    }
    Ok(material)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A square whose texture coordinates are `uv` of its corners.
    fn square(uv: impl Fn(Vec2) -> Vec2) -> SurfaceMesh {
        let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
        let positions = corners.map(|c| [c.x, c.y, 0.0]);
        let uvs = corners.map(|c| uv(c).to_array());
        SurfaceMesh::new(&positions, &uvs, [0, 1, 2, 0, 2, 3].into_iter()).unwrap()
    }

    fn image(edge: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Image {
        let pixels = (0..edge * edge).flat_map(|i| color(i % edge, i / edge));
        let size = Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: 1,
        };
        let mut image = Image::new(
            size,
            TextureDimension::D2,
            pixels.collect(),
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::default(),
        );
        image.sampler = crate::project_assets::repeating();
        image
    }

    #[test]
    fn redraw_filters_signed_half_float_values_without_byte_clipping() {
        let source = Image::new(
            Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            [[4., -0.5, 0.125, 1.], [2., 0., 0.375, 1.]]
                .into_iter()
                .flat_map(crate::paint_pixels::encode)
                .collect(),
            TextureFormat::Rgba16Float,
            RenderAssetUsages::default(),
        );
        let at = Origin {
            uv: Vec2::splat(0.5),
            face: 0,
        };
        let drawn = redraw(&source, &[at], None, (1, 1)).unwrap();
        assert_eq!(drawn.texture_descriptor.format, TextureFormat::Rgba16Float);
        assert_eq!(
            drawn.data.unwrap(),
            crate::paint_pixels::encode([3., -0.25, 0.25, 1.])
        );
    }

    #[test]
    fn a_repeated_texture_looks_the_same_in_its_new_layout() {
        let old = square(|c| c * 4.0 + 7.0);
        let new = Arc::new(square(|c| c));
        let new = SurfaceAtlas::new(new, 256, 256).unwrap();
        let checks = image(2, |x, y| [((x + y) % 2 * 200) as u8, 9, 0, 255]);
        let origins = origins(&old, &new);
        let drawn = redraw(&checks, &origins, None, (256, 256)).unwrap();
        let pixels = drawn.data.as_ref().unwrap();
        let at = |x: usize, y: usize| pixels[(y * 256 + x) * 4];
        // Each of the four repeats takes 64 texels, and each of its texels 32. Half a
        // texel beside the middle, the neighbours already show a little.
        for (x, y) in [(0, 0), (1, 0), (3, 2), (7, 7), (6, 1)] {
            let expected = if (x + y) % 2 == 0 { 0 } else { 200 };
            let found = at(x * 32 + 16, y * 32 + 16);
            assert!(found.abs_diff(expected) < 8, "{x} {y}: {found}");
        }
    }

    #[test]
    fn bumps_keep_leaning_the_same_way_when_a_layout_turns() {
        // The new layout is turned by a quarter and mirrored in the second case.
        for turned in [
            (|c: Vec2| Vec2::new(1.0 - c.y, c.x)) as fn(Vec2) -> Vec2,
            |c| Vec2::new(c.y, c.x),
        ] {
            let old = square(|c| c);
            let atlas = SurfaceAtlas::new(Arc::new(square(turned)), 32, 32).unwrap();
            // Leans toward growing x of the object.
            let slope = image(4, |_, _| [227, 128, 200, 255]);
            let turns = turns(&old, atlas.mesh());
            let drawn = redraw(&slope, &origins(&old, &atlas), Some(&turns), (32, 32)).unwrap();
            let texel = &drawn.data.as_ref().unwrap()[(16 * 32 + 16) * 4..][..3];
            let (along, across) =
                frame(old.face_positions(0), atlas.mesh().face_uvs(0).unwrap()).unwrap();
            let lean = |v: u8| (v as f32 - 127.5) / 127.5;
            let world = along * lean(texel[0]) + across * lean(texel[1]);
            assert!(world.x > 0.75 && world.y.abs() < 0.02, "{world}");
        }
    }

    #[test]
    fn directions_are_those_the_renderer_shades_with() {
        for uv in [(|c| c) as fn(Vec2) -> Vec2, |c| Vec2::new(c.y, c.x)] {
            let surface = square(uv);
            let mut mesh: Mesh = Rectangle::new(1.0, 1.0).into();
            let positions: Vec<Vec3> = [0, 1].map(|f| surface.face_positions(f)).concat();
            let uvs = [0, 1].map(|f| surface.face_uvs(f).unwrap()).concat();
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![Vec3::Z; 6]);
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
            mesh.insert_indices(bevy::mesh::Indices::U32((0..6).collect()));
            mesh.generate_tangents().unwrap();
            let tangents = mesh.attribute(Mesh::ATTRIBUTE_TANGENT).unwrap();
            let bevy::mesh::VertexAttributeValues::Float32x4(tangents) = tangents else {
                panic!("tangents of another kind");
            };
            let tangent = Vec4::from(tangents[0]);
            let (along, across) =
                frame(surface.face_positions(0), surface.face_uvs(0).unwrap()).unwrap();
            assert!(along.distance(tangent.truncate()) < 1.0e-4);
            let bitangent = Vec3::Z.cross(tangent.truncate()) * tangent.w;
            assert!(across.distance(bitangent) < 1.0e-4, "{across} {bitangent}");
        }
    }
}
