//! Drawings on canvases. They stand in the scene without being part of it: only the camera
//! sees them, and they neither take nor hold back light.
use super::*;
use pentimento_renderer::table;

pub(crate) struct Canvas {
    surface: painting::RayMesh,
    picture: Option<Picture>,
    /// Multiplied by its own coverage, like the picture.
    color: Vec4,
}

/// The canvases that are shown now.
pub(super) fn capture(world: &mut World) -> Result<Vec<Canvas>, String> {
    let mut query = world.query_filtered::<(
        Entity,
        &Mesh3d,
        &MeshMaterial3d<StandardMaterial>,
        &Transform,
        Option<&Visibility>,
    ), With<crate::CanvasPlane>>();
    let mut shown: Vec<_> = query
        .iter(world)
        .filter(|(.., visible)| *visible != Some(&Visibility::Hidden))
        .map(|(entity, mesh, material, place, _)| {
            (entity, mesh.0.id(), material.0.id(), place.compute_affine())
        })
        .collect();
    if shown.is_empty() {
        return Ok(Vec::new());
    }
    shown.sort_unstable_by_key(|(entity, ..)| *entity);
    let meshes = world.resource::<Assets<Mesh>>();
    let materials = world.resource::<Assets<StandardMaterial>>();
    let images = world.resource::<Assets<Image>>();
    let loading = "A canvas is still loading.";
    let mut out = Vec::with_capacity(shown.len());
    for (_, mesh, material, place) in shown {
        let quad = meshes.get(mesh).and_then(piece).ok_or(loading)?;
        let material = materials.get(material).ok_or(loading)?;
        let texture = material.base_color_texture.as_ref();
        let picture = match texture {
            Some(texture) => {
                let image = images.get(texture).ok_or(loading)?;
                let bytes = image.data.as_ref().map_or(0, Vec::len);
                painting::memory::room_for(bytes as u64).map_err(|e| e.to_string())?;
                Some(picture(image).ok_or("A canvas has an unknown kind of texture.")?)
            }
            None => None,
        };
        let positions = quad
            .positions
            .iter()
            .map(|p| place.transform_point3(Vec3::from(*p)))
            .collect();
        let corners = quad.indices.chunks_exact(3).map(|v| [v[0], v[1], v[2]]);
        let surface = painting::RayMesh::new(positions, corners.collect(), quad.uvs)
            .map_err(|e| format!("Cannot show a canvas: {e:?}"))?;
        let mut color = Vec4::from_array(material.base_color.to_linear().to_f32_array());
        if material.alpha_mode != AlphaMode::Premultiplied {
            color = (color.truncate() * color.w).extend(color.w);
        }
        out.push(Canvas {
            surface,
            picture,
            color,
        });
    }
    Ok(out)
}

/// The canvases as data, for a tracer on the GPU.
pub(crate) fn table(
    canvases: &[Canvas],
) -> Result<(Vec<table::CanvasFace>, Vec<table::Picture>), String> {
    let (mut faces, mut pictures) = (Vec::new(), Vec::new());
    for (i, canvas) in canvases.iter().enumerate() {
        let picture = canvas.picture.as_ref().map(|from| {
            let pixels = match from.half {
                true => table::Pixels::Extended(
                    from.rgba
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .map(|&p| Vec4::from_array(crate::paint_pixels::decode(p)))
                        .collect(),
                ),
                false => table::Pixels::Bytes {
                    rgba: from.rgba.clone(),
                    srgb: from.srgb,
                },
            };
            pictures.push(table::Picture {
                width: from.width,
                height: from.height,
                pixels,
                repeats: from.repeats,
            });
            pictures.len() - 1
        });
        let surface = &canvas.surface;
        faces.extend((0..surface.face_count() as u32).map(|face| {
            let uvs = surface.face_uvs(face);
            table::CanvasFace {
                corners: surface.face_positions(face),
                picture: picture.filter(|_| uvs.is_some()),
                uvs: uvs.unwrap_or_default(),
                canvas: i as u32,
                color: canvas.color,
            }
        }));
    }
    Ok((faces, pictures))
}

/// Lay the canvases before `distance` over what a ray of the camera found. They show their
/// colours whatever the exposure is, so `unit` is the light that is seen as white.
pub(super) fn over(
    canvases: &[Canvas],
    (origin, dir): (Vec3, Vec3),
    distance: f32,
    unit: f32,
    behind: Vec4,
) -> Vec4 {
    let mut met: Vec<(f32, Vec4)> = canvases
        .iter()
        .filter_map(|canvas| {
            let sides = painting::FaceSides::Both;
            let hit = canvas.surface.raycast(origin, dir, distance, sides)?;
            let texel = canvas
                .picture
                .as_ref()
                .zip(canvas.surface.uv(&hit.point))
                .map_or(Vec4::ONE, |(picture, uv)| picture.sample(uv));
            Some((hit.t, canvas.color * texel))
        })
        .collect();
    met.sort_by(|a, b| b.0.total_cmp(&a.0));
    met.into_iter().fold(behind, |behind, (_, color)| {
        (color.truncate() * unit).extend(color.w) + behind * (1. - color.w)
    })
}

/// A square in front of a camera that looks along -Z, with four half transparent texels.
#[cfg(test)]
pub(super) fn example(at: Vec3, half: bool) -> Canvas {
    let corners = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]];
    let positions = corners.map(|[x, y]| at + 0.4 * Vec3::new(x, y, 0.));
    let uvs = vec![[0., 1.], [1., 1.], [1., 0.], [0., 0.]];
    let texels = [
        [0.5, 0.1, 0., 0.6],
        [0., 0.4, 0., 0.5],
        [0., 0., 0.7, 0.8],
        [0.; 4],
    ];
    let bytes = |v: [f32; 4]| v.map(|v| (v * 255.) as u8);
    Canvas {
        surface: painting::RayMesh::new(positions.into(), vec![[0, 1, 2], [0, 2, 3]], uvs).unwrap(),
        picture: Some(Picture {
            width: 2,
            height: 2,
            rgba: match half {
                true => texels.map(crate::paint_pixels::encode).concat(),
                false => texels.map(bytes).concat(),
            },
            srgb: !half,
            half,
            repeats: false,
        }),
        color: Vec4::splat(0.9),
    }
}
