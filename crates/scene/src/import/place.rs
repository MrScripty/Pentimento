//! Adds a model that has been read to the scene.

use super::{Material, Model};
use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use pentimento_ipc::EditMode;
use std::path::PathBuf;

/// Objects a model must not stand in, which leaves out the ground and canvases.
#[cfg(feature = "selection")]
type Solid = (
    With<Mesh3d>,
    With<crate::Selectable>,
    Without<crate::CanvasPlane>,
);
#[cfg(not(feature = "selection"))]
type Solid = (With<Mesh3d>, Without<crate::CanvasPlane>);

/// Read a model in the background and add it to the scene once it is complete.
pub(crate) fn import(world: &mut World, path: &str) {
    let path = PathBuf::from(path.trim());
    let room = crate::project::object_room(world);
    let most = crate::graphics_limits::largest_buffer(world);
    crate::project::run_file_work(world, "Import", "Importing the model.", move || {
        let model = super::read(&path, room)?;
        for object in &model.objects {
            crate::graphics_limits::check(&object.mesh, most)
                .map_err(|e| format!("{:?} is too large. {e}", object.name))?;
        }
        Ok(Box::new(move |world: &mut World| add(world, model)))
    });
}

/// Where a model of this size does not touch another object: the middle of the
/// scene, or the right of everything in it.
fn free_place(world: &mut World, size: Vec3) -> Vec3 {
    let boxes: Vec<(Vec3, Vec3)> = world
        .query_filtered::<(&Aabb, &GlobalTransform), Solid>()
        .iter(world)
        .map(|(bounds, place)| {
            let half = place.affine().matrix3.abs() * bounds.half_extents;
            let center = place.affine().transform_point3a(bounds.center);
            ((center - half).into(), (center + half).into())
        })
        .collect();
    let half = size * 0.5;
    let blocked = boxes.iter().any(|(low, high)| {
        low.x < half.x && high.x > -half.x && low.z < half.z && high.z > -half.z
    });
    if !blocked {
        return Vec3::ZERO;
    }
    let right = boxes.iter().map(|(_, high)| high.x).fold(0.0, f32::max);
    Vec3::X * (right + half.x + 0.25)
}

/// Add every object of the model at once. Fails without changing anything if the
/// scene filled up meanwhile.
pub(super) fn add(world: &mut World, mut model: Model) -> Result<String, String> {
    if model.objects.len() > crate::project::object_room(world) {
        return Err("The scene has no room for more objects.".into());
    }
    let place = free_place(world, model.size);
    let mut images = world
        .get_resource_mut::<Assets<Image>>()
        .ok_or("Image assets unavailable")?;
    let textures: Vec<Option<Handle<Image>>> = std::mem::take(&mut model.textures)
        .into_iter()
        .map(|image| image.map(|image| images.add(image)))
        .collect();
    // In the other modes the tools stay with the object they are used on.
    let select = crate::edit_mode::current(world) == EditMode::None;
    #[cfg(feature = "selection")]
    if select {
        crate::selection::clear(world);
    }
    let count = model.objects.len();
    let mut added = Vec::with_capacity(count);
    let mut number = crate::add_object::project_counter(world);
    for object in model.objects {
        let from = object.material.map(|m| &model.materials[m]);
        let textured = object.mesh.contains_attribute(Mesh::ATTRIBUTE_UV_0);
        let material = from.map_or_else(crate::add_object::plain_material, |from| {
            finished(from, &textures, textured)
        });
        let mut transform = object.transform;
        transform.translation += place;
        // Painting and sculpting change the assets, so every object has its own.
        let mesh = world.resource_mut::<Assets<Mesh>>().add(object.mesh);
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(material);
        number += 1;
        let entity = world
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                transform,
                // Known already, so the camera can frame the object at once.
                GlobalTransform::from(transform),
                object.bounds,
                Name::new(object.name),
            ))
            .id();
        #[cfg(feature = "selection")]
        crate::selection::register(world, entity, format!("object_{number}"), select);
        added.push(entity);
    }
    #[cfg(feature = "atmosphere")]
    crate::look::history::added(world, added);
    #[cfg(not(feature = "atmosphere"))]
    let _ = added;
    crate::add_object::restore_project_counter(world, number);
    if select {
        crate::camera::frame_object(world);
    }
    let objects = match count {
        1 => "1 object".to_owned(),
        count => format!("{count} objects"),
    };
    let mut message = format!(
        "Imported {}: {objects}, {} triangles.",
        model.name, model.triangles
    );
    for note in &model.notes {
        message += " ";
        message += note;
    }
    Ok(message)
}

/// The material with those of its textures that could be read.
fn finished(
    from: &Material,
    textures: &[Option<Handle<Image>>],
    textured: bool,
) -> StandardMaterial {
    let texture = |at: Option<usize>| at.filter(|_| textured).and_then(|at| textures[at].clone());
    let emissive = texture(from.emissive);
    StandardMaterial {
        base_color_texture: texture(from.color),
        metallic_roughness_texture: texture(from.surface),
        normal_map_texture: texture(from.normal),
        occlusion_texture: texture(from.occlusion),
        // Without its texture the whole object would glow.
        emissive: match (from.emissive, &emissive) {
            (Some(_), None) => LinearRgba::BLACK,
            _ => from.standard.emissive,
        },
        emissive_texture: emissive,
        ..from.standard.clone()
    }
}
