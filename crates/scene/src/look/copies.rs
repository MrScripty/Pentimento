//! Copies of objects and lights, with their paint and sculpted surfaces.

use super::light_pattern::Slide;
use super::{SceneLight, history, lights};
use crate::object_material;
use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use std::sync::Arc;

/// Copy objects and put the copies beside them, selected.
pub fn duplicate(world: &mut World, entities: &[Entity]) -> Result<(), String> {
    duplicate_as(world, entities, false)
}

pub(super) fn duplicate_as(
    world: &mut World,
    entities: &[Entity],
    editable: bool,
) -> Result<(), String> {
    if entities.is_empty() {
        return Err("Select the objects to duplicate first.".into());
    }
    let canvas = |e: &Entity| world.get::<crate::CanvasPlane>(*e).is_some();
    if entities.iter().any(canvas) {
        return Err("A canvas cannot be duplicated. Add a new one instead.".into());
    }
    let is_light = |e: &&Entity| world.get::<SceneLight>(**e).is_some();
    let new_lights = entities.iter().filter(is_light).count();
    lights::check_ids(world, new_lights)?;
    let mut numbers = crate::add_object::numbers(world, entities.len() - new_lights)?;
    let last = *numbers.end();
    let beside = width(world, entities) * 1.1;
    // Everything is read first, so that an object which cannot be copied changes nothing.
    let originals = entities.iter().map(|e| Original::read(world, *e));
    let mut originals: Vec<Original> = originals.collect::<Result<_, _>>()?;
    if editable {
        for original in &mut originals {
            let Kind::Object(object) = &mut original.kind else {
                return Err("Choose meshes to make editable copies.".into());
            };
            object.make_editable(world)?;
            original.name.push_str(" copy");
        }
    }
    let previous = crate::selection::take(world);
    let mut copies = Vec::new();
    for original in originals {
        let copy = original.place(world, beside, &mut numbers);
        crate::selection::add(world, copy);
        copies.push(copy);
    }
    crate::add_object::restore_project_counter(world, last);
    history::added(world, copies, Some(previous));
    Ok(())
}

/// Extent of the objects together along the X axis.
fn width(world: &World, entities: &[Entity]) -> f32 {
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for entity in entities {
        let place = world.get::<Transform>(*entity).copied().unwrap_or_default();
        let (middle, half) = match world.get::<Aabb>(*entity) {
            Some(bounds) => {
                let affine = place.compute_affine();
                let half = affine.matrix3.abs() * bounds.half_extents;
                (affine.transform_point3a(bounds.center).x, half.x)
            }
            None => (place.translation.x, 0.25),
        };
        low = low.min(middle - half);
        high = high.max(middle + half);
    }
    (high - low).max(0.01)
}

/// The number and pixels of a paint layer.
type Layer = crate::projection_painting::ProjectionLayer;

#[cfg(feature = "mesh_painting")]
enum Paint {
    None,
    Layers(painting::uv_layers::UvLayersDocument),
    Direct(crate::project_uv::DirectUvDocument),
}

struct Object {
    animation: Option<crate::animation::Animation>,
    mesh: Mesh,
    material: StandardMaterial,
    waves: crate::waves::Waves,
    #[cfg(feature = "mesh_painting")]
    storage: Option<painting::MeshStorageMode>,
    #[cfg(feature = "mesh_painting")]
    paint: Paint,
    #[cfg(feature = "mesh_painting")]
    height: Option<crate::painted_height::PaintedHeight>,
    #[cfg(feature = "mesh_painting")]
    shading: Option<crate::surface_shading::OwnSurface>,
    #[cfg(feature = "sculpting")]
    surface: Option<sculpting::ChunkedMesh>,
    #[cfg(feature = "sculpting")]
    guides: Option<crate::sculpt_mode::SculptGuides>,
    #[cfg(feature = "mesh_editing")]
    polygons: Option<crate::ModelPolygons>,
    projection: Option<((u32, u32), Vec<Layer>)>,
}

struct Original {
    name: String,
    place: Transform,
    bounds: Option<Aabb>,
    kind: Kind,
}

enum Kind {
    Light(pentimento_ipc::LightSettings, Option<Arc<Slide>>),
    Object(Box<Object>),
}

impl Original {
    fn read(world: &World, entity: Entity) -> Result<Self, String> {
        let name = world.get::<Name>(entity).map_or("Object", |n| n.as_str());
        let kind = match world.get::<SceneLight>(entity) {
            Some(light) => Kind::Light(light.settings.clone(), light.slide.clone()),
            None => Kind::Object(Box::new(Object::read(world, entity)?)),
        };
        Ok(Self {
            name: name.to_owned(),
            place: world.get::<Transform>(entity).copied().unwrap_or_default(),
            bounds: world.get::<Aabb>(entity).copied(),
            kind,
        })
    }

    fn place(
        self,
        world: &mut World,
        beside: f32,
        numbers: &mut impl Iterator<Item = u64>,
    ) -> Entity {
        let mut place = self.place;
        place.translation.x += beside;
        let entity = match self.kind {
            Kind::Light(light, slide) => {
                return lights::spawn(world, light, slide, self.name, place);
            }
            Kind::Object(object) => object.place(world, place),
        };
        world.entity_mut(entity).insert(Name::new(self.name));
        if let Some(bounds) = self.bounds {
            world.entity_mut(entity).insert(bounds);
        }
        let number = numbers
            .next()
            .expect("one identifier reserved per non-light copy");
        crate::selection::register(world, entity, format!("object_{number}"), false);
        entity
    }
}

impl Object {
    fn make_editable(&mut self, world: &mut World) -> Result<(), String> {
        self.animation = None;
        #[cfg(feature = "mesh_editing")]
        {
            self.polygons = None;
        }
        #[cfg(feature = "sculpting")]
        {
            self.surface = None;
            self.guides = None;
        }
        #[cfg(feature = "mesh_painting")]
        {
            if self
                .projection
                .as_ref()
                .is_some_and(|(_, layers)| !layers.is_empty())
            {
                return Err("Commit the projection before converting the mesh.".into());
            }
            let painted = match self.storage {
                Some(painting::MeshStorageMode::UvAtlas { resolution }) => Some(resolution),
                Some(_) => return Err("Choose an object with UV paint.".into()),
                None => None,
            };
            if self.mesh.contains_attribute(Mesh::ATTRIBUTE_COLOR) {
                self.mesh = crate::editable::prepare(
                    world,
                    self.mesh.clone(),
                    &mut self.material,
                    painted,
                    None,
                )?;
            } else {
                self.mesh.remove_attribute(Mesh::ATTRIBUTE_UV_1);
            }
        }
        #[cfg(not(feature = "mesh_painting"))]
        {
            let _ = world;
            if self.mesh.contains_attribute(Mesh::ATTRIBUTE_COLOR) {
                return Err("Baking vertex colors needs the painting feature.".into());
            }
            self.mesh.remove_attribute(Mesh::ATTRIBUTE_UV_1);
        }
        Ok(())
    }

    fn read(world: &World, entity: Entity) -> Result<Self, String> {
        let missing = "This object is still loading. Try again in a moment.";
        let handle = world.get::<Mesh3d>(entity).ok_or(missing)?;
        let mesh = world.resource::<Assets<Mesh>>().get(&handle.0);
        let mesh = mesh.ok_or(missing)?.clone();
        let mut material = object_material::unpainted(world, entity).ok_or(missing)?;
        #[cfg(feature = "mesh_painting")]
        let (storage, paint) = Self::paint(world, entity, &mut material)?;
        #[cfg(not(feature = "mesh_painting"))]
        let _ = &mut material;
        #[cfg(feature = "sculpting")]
        let surface = match world.get::<crate::sculpt_mode::SculptSurface>(entity) {
            Some(surface) => Some(surface.current(&mesh).ok_or(missing)?.clone()),
            None => None,
        };
        let projection = world
            .get::<crate::ProjectionTarget>(entity)
            .and_then(|target| match target.storage_mode {
                painting::MeshStorageMode::UvAtlas { resolution } => Some(resolution),
                painting::MeshStorageMode::Ptex { .. } => None,
            })
            .map(|resolution| {
                let targets = world.get_resource::<crate::ProjectionTargets>();
                let layers = targets.map(|t| t.document_layers(entity));
                (resolution, layers.unwrap_or_default())
            });
        Ok(Self {
            animation: world.get(entity).cloned(),
            mesh,
            material,
            waves: crate::waves::Waves::of_object(world, entity),
            #[cfg(feature = "mesh_painting")]
            storage,
            #[cfg(feature = "mesh_painting")]
            paint,
            #[cfg(feature = "mesh_painting")]
            height: world.get(entity).copied(),
            #[cfg(feature = "mesh_painting")]
            shading: world.get(entity).cloned(),
            #[cfg(feature = "sculpting")]
            surface,
            #[cfg(feature = "sculpting")]
            guides: world.get(entity).cloned(),
            #[cfg(feature = "mesh_editing")]
            polygons: world.get(entity).cloned(),
            projection,
        })
    }

    #[cfg(feature = "mesh_painting")]
    fn paint(
        world: &World,
        entity: Entity,
        material: &mut StandardMaterial,
    ) -> Result<(Option<painting::MeshStorageMode>, Paint), String> {
        let Some(paintable) = world.get::<crate::PaintableMesh>(entity) else {
            return Ok((None, Paint::None));
        };
        let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity);
        let materials = world.resource::<Assets<StandardMaterial>>();
        let shown = handle.and_then(|h| materials.get(&h.0));
        let shown = shown.ok_or("This object has no material.")?.clone();
        let paint = match crate::uv_layer_scene::capture(world, entity, &shown)? {
            Some((layers, original)) => {
                *material = original;
                Paint::Layers(layers)
            }
            None => match crate::project_uv::capture(world, entity, &shown)? {
                Some((pixels, original)) => {
                    *material = original;
                    Paint::Direct(pixels)
                }
                None => Paint::None,
            },
        };
        Ok((Some(paintable.storage_mode), paint))
    }

    fn place(self, world: &mut World, place: Transform) -> Entity {
        #[cfg(feature = "sculpting")]
        let surface = self
            .surface
            .map(|surface| crate::sculpt_mode::SculptSurface::new(surface, &self.mesh));
        let mesh = world.resource_mut::<Assets<Mesh>>().add(self.mesh);
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(self.material);
        let entity = world
            .spawn((Mesh3d(mesh), MeshMaterial3d(material.clone()), place))
            .id();
        self.waves.give(&mut world.entity_mut(entity));
        if let Some(animation) = self.animation {
            world.entity_mut(entity).insert(animation);
        }
        #[cfg(feature = "sculpting")]
        if let Some(surface) = surface {
            world.entity_mut(entity).insert(surface);
        }
        #[cfg(feature = "sculpting")]
        if let Some(guides) = self.guides {
            world.entity_mut(entity).insert(guides);
        }
        #[cfg(feature = "mesh_editing")]
        if let Some(polygons) = self.polygons {
            world.entity_mut(entity).insert(polygons);
        }
        #[cfg(feature = "mesh_painting")]
        if let Some(height) = self.height {
            world.entity_mut(entity).insert(height);
        }
        #[cfg(feature = "mesh_painting")]
        if let Some(shading) = self.shading {
            world.entity_mut(entity).insert(shading);
        }
        #[cfg(feature = "mesh_painting")]
        if let Some(storage_mode) = self.storage {
            let mesh_id = crate::paint_receivers::free_id(world);
            world.entity_mut(entity).insert(crate::PaintableMesh {
                mesh_id,
                storage_mode,
            });
            match self.paint {
                Paint::None => {}
                Paint::Layers(layers) => {
                    crate::uv_layer_scene::install(world, entity, mesh_id, layers, material);
                }
                Paint::Direct(pixels) => {
                    crate::project_uv::install(world, entity, mesh_id, pixels, material);
                }
            }
        }
        if let Some((resolution, layers)) = self.projection {
            let target = crate::ProjectionTarget::uv_atlas(resolution);
            world.entity_mut(entity).insert(target);
            if let Some(mut targets) = world.get_resource_mut::<crate::ProjectionTargets>() {
                targets.restore_document_layers(entity, resolution, layers);
            }
        }
        entity
    }
}
