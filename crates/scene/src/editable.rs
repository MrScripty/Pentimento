//! Convert a *copy* of the shown triangle mesh to the attributes understood
//! by topology editors. Keep the original, its secondary UVs and its rig intact.
use bevy::prelude::*;

#[cfg(any(feature = "mesh_editing", feature = "sculpting"))]
pub(crate) fn protected(world: &World, entity: Entity) -> bool {
    let Some(asset) = world.get::<Mesh3d>(entity) else {
        return false;
    };
    world
        .get_resource::<Assets<Mesh>>()
        .and_then(|meshes| meshes.get(&asset.0))
        .is_some_and(|mesh| {
            mesh.contains_attribute(Mesh::ATTRIBUTE_COLOR)
                || mesh.contains_attribute(Mesh::ATTRIBUTE_UV_1)
        })
}

#[cfg(any(feature = "mesh_editing", feature = "sculpting"))]
pub(crate) const PROTECTED: &str = "Topology edits can change vertex colors or secondary UVs. Use Edit > Make editable copy to bake colors and keep the original.";

#[cfg(all(feature = "atmosphere", feature = "mesh_painting"))]
pub(crate) fn prepare(
    world: &mut World,
    mut mesh: Mesh,
    material: &mut StandardMaterial,
    painted: Option<(u32, u32)>,
    requested: Option<[u32; 2]>,
) -> Result<Mesh, String> {
    mesh.remove_attribute(Mesh::ATTRIBUTE_UV_1);
    if !mesh.contains_attribute(Mesh::ATTRIBUTE_COLOR) {
        return Ok(mesh);
    }
    let requested = requested.map(<(u32, u32)>::from);
    if painted.is_some() && requested.is_some() && painted != requested {
        return Err("Keep the existing paint size. Resize the copy after conversion.".into());
    }
    let images = world.resource::<Assets<Image>>();
    let original = material
        .base_color_texture
        .as_ref()
        .and_then(|t| images.get(t));
    let size = painted
        .or(requested)
        .or_else(|| original.map(|image| (image.width(), image.height())))
        .unwrap_or((
            crate::paint_receivers::RESOLUTION,
            crate::paint_receivers::RESOLUTION,
        ));
    crate::graphics_limits::texture(size, crate::graphics_limits::texture_edge(world))?;
    painting::memory::room_for((u64::from(size.0) * u64::from(size.1)).saturating_mul(96))
        .map_err(|e| e.to_string())?;

    // Re-use the ordinary editor layout. This transient entity owns only the
    // copied mesh and is removed on both success and failure.
    let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
    let entity = world.spawn(Mesh3d(handle)).id();
    let result = if painted.is_none() {
        crate::uv_layout::separate_textured(world, entity, material, size, requested)
    } else {
        Ok((size, None))
    };
    let id = world.get::<Mesh3d>(entity).unwrap().0.id();
    world.despawn(entity);
    let (size, changed) = result?;
    if let Some(new) = changed {
        *material = new;
    }
    let mut mesh = world
        .resource_mut::<Assets<Mesh>>()
        .remove(id)
        .ok_or("Missing copied geometry")?;
    let image = bake(&mesh, material, world.resource::<Assets<Image>>(), size)?;
    mesh.remove_attribute(Mesh::ATTRIBUTE_COLOR);
    material.base_color_texture = Some(world.resource_mut::<Assets<Image>>().add(image));
    Ok(mesh)
}

#[cfg(all(feature = "atmosphere", feature = "mesh_painting"))]
fn bake(
    mesh: &Mesh,
    material: &StandardMaterial,
    images: &Assets<Image>,
    (width, height): (u32, u32),
) -> Result<Image, String> {
    use bevy::asset::RenderAssetUsages;
    use bevy::mesh::VertexAttributeValues;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    use painting::srgb::{linear_to_srgb, srgb_to_linear};
    let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
    else {
        return Err("Expected one linear RGBA value per vertex".into());
    };
    let surface = crate::surface_cache::build(mesh).ok_or("Cannot read the copied triangles")?;
    if !painting::unwrap::uvs_are_paintable(&surface, width, height) {
        return Err("The painted surface needs separate UVs to store its vertex colors.".into());
    }
    let atlas = painting::SurfaceAtlas::new(surface, width, height)
        .ok_or("Cannot rasterize colors on this mesh")?;
    let resized;
    let mut format = TextureFormat::Rgba8UnormSrgb;
    let original = if let Some(handle) = &material.base_color_texture {
        let image = images.get(handle).ok_or("Missing original color image")?;
        format = image.texture_descriptor.format;
        if !matches!(
            format,
            TextureFormat::Rgba8UnormSrgb | TextureFormat::Rgba16Float
        ) {
            return Err(
                "Baking vertex colors needs an RGBA8 sRGB or linear RGBA16F base image.".into(),
            );
        }
        let matching = if (image.width(), image.height()) == (width, height) {
            image
        } else {
            resized = crate::uv_layer_scene::resized_image(image, width, height)
                .ok_or("Cannot resize the original color image")?;
            &resized
        };
        let data = matching
            .data
            .as_deref()
            .ok_or("Missing base image pixels")?;
        let stride = if format == TextureFormat::Rgba16Float {
            8
        } else {
            4
        };
        if data.len() != width as usize * height as usize * stride {
            return Err("Incomplete base image".into());
        }
        Some(data)
    } else {
        None
    };
    let count = width as usize * height as usize;
    let half = format == TextureFormat::Rgba16Float;
    let pixels = if half || colors.iter().copied().any(crate::paint_pixels::extended) {
        format = TextureFormat::Rgba16Float;
        // The byte atlas helper bounds vertex RGB to the display gamut. Keep
        // extended vertex colors through interpolation and only constrain alpha.
        let mut pixels = vec![crate::paint_pixels::encode([1.; 4]); count];
        for face in 0..atlas.mesh().face_count() as u32 {
            let corners = atlas.mesh().render_corners(face);
            if corners.iter().any(|&v| v as usize >= colors.len()) {
                return Err("Missing color for a vertex on the surface".into());
            }
            let [a, b, c] = corners.map(|v| Vec4::from_array(colors[v as usize]));
            atlas.visit_face(face, |i, w| {
                let index = i as usize;
                let mut tint = a * w.x + b * w.y + c * w.z;
                tint.w = tint.w.clamp(0., 1.);
                let source = match original {
                    Some(bytes) if half => {
                        crate::paint_pixels::decode(bytes.as_chunks::<8>().0[index])
                    }
                    Some(bytes) => {
                        let [r, g, b, a] = bytes.as_chunks::<4>().0[index];
                        [
                            srgb_to_linear(r),
                            srgb_to_linear(g),
                            srgb_to_linear(b),
                            a as f32 / 255.,
                        ]
                    }
                    None => [1.; 4],
                };
                pixels[index] =
                    crate::paint_pixels::encode(crate::paint_pixels::tint(source, tint.to_array()));
            });
        }
        pixels.into_flattened()
    } else {
        let mut pixels = vec![[255; 4]; count];
        atlas.vertex_colors(colors, |i, tint| {
            let index = i as usize;
            let raw = original.map_or([255; 4], |v| v.as_chunks::<4>().0[index]);
            let mut baked = [0; 4];
            for c in 0..3 {
                baked[c] = linear_to_srgb(srgb_to_linear(raw[c]) * tint[c]);
            }
            baked[3] = (raw[3] as f32 * tint[3]).round() as u8;
            pixels[index] = baked;
        })?;
        pixels.into_flattened()
    };
    Ok(Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        format,
        RenderAssetUsages::default(),
    ))
}

#[cfg(all(test, feature = "atmosphere", feature = "mesh_painting"))]
#[test]
fn editable_copy_preserves_signed_linear_vertex_colors() {
    use bevy::render::render_resource::TextureFormat;
    let mut mesh = Mesh::from(Rectangle::new(2., 2.));
    let color = [2.5f32, -0.25, 0.5, 0.75];
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![color; mesh.count_vertices()]);
    let image = bake(
        &mesh,
        &StandardMaterial::default(),
        &Assets::<Image>::default(),
        (32, 32),
    )
    .unwrap();
    assert_eq!(image.texture_descriptor.format, TextureFormat::Rgba16Float);
    let bytes = image.data.unwrap();
    assert_eq!(
        crate::paint_pixels::decode(bytes.as_chunks::<8>().0[16 * 32 + 16]),
        color
    );
}
