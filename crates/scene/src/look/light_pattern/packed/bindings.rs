//! The atlas uses Bevy's existing lightmap binding. A zero UV rectangle
//! distinguishes it from a regular baked lightmap supplied by a host.
use super::*;
use bevy::pbr::{Lightmap, decal::clustered::RenderClusteredDecals};
use bevy::render::{Extract, sync_world::RenderEntity};

#[derive(Component)]
struct Illuminated;

pub(super) struct Atlas {
    pub image: Handle<Image>,
    pub lights: Vec<Entity>,
    pub array: bool,
}

#[derive(Resource, Default)]
pub(super) struct Bindings {
    shown: Option<Atlas>,
    requested: Option<Atlas>,
    applied: bool,
}

impl Bindings {
    pub fn clear(&mut self, world: &mut World) {
        self.unbind(world);
        self.shown = None;
        self.requested = None;
    }

    pub fn replace(&mut self, world: &mut World, next: Atlas) {
        // Bevy releases a lightmap slot on removal during extraction. The
        // replacement can be bound on the next frame after upload.
        if !next.array {
            self.clear(world);
        }
        self.requested = Some(next);
    }

    pub fn show(&mut self, world: &mut World) {
        if let Some(next) = self.requested.take() {
            self.shown = Some(next);
        }
        self.bind(world);
    }

    pub fn pending(&self) -> bool {
        self.requested.is_some()
    }

    fn unbind(&mut self, world: &mut World) {
        if !self.applied {
            return;
        }
        let entities: Vec<_> = world
            .query_filtered::<Entity, With<Illuminated>>()
            .iter(world)
            .collect();
        for entity in entities {
            world.entity_mut(entity).remove::<(Illuminated, Lightmap)>();
        }
        self.applied = false;
    }

    fn bind(&mut self, world: &mut World) {
        if crate::look::view::exact_colors(world.get_resource::<crate::PaintMode>()) {
            self.unbind(world);
            return;
        }
        let Some(image) = &self.shown else {
            return;
        };
        if image.array {
            return;
        }
        let mut query = world.query_filtered::<Entity, (
            With<Mesh3d>,
            With<MeshMaterial3d<StandardMaterial>>,
            Without<crate::CanvasPlane>,
            Without<Lightmap>,
        )>();
        let entities: Vec<_> = query.iter(world).collect();
        for entity in entities {
            world.entity_mut(entity).insert((
                Illuminated,
                Lightmap {
                    image: image.image.clone(),
                    uv_rect: Rect::new(0., 0., 0., 0.),
                    bicubic_sampling: false,
                },
            ));
            self.applied = true;
        }
    }
}

// Bevy provides the resulting decal index to both spot and sun shaders.
// Keep a slot even for a temporarily hidden entity to preserve correspondence
// with the immutable records in the currently bound texture.
pub(super) fn extract(
    bindings: Extract<Res<Bindings>>,
    entities: Extract<Query<RenderEntity>>,
    mut table: ResMut<RenderClusteredDecals>,
) {
    let Some(atlas) = bindings.shown.as_ref() else {
        return;
    };
    if !atlas.array && (!bindings.applied || !table.is_empty()) {
        return;
    }
    for (i, &id) in atlas.lights.iter().enumerate() {
        let entity = entities.get(id).unwrap_or(Entity::PLACEHOLDER);
        let image = atlas.array.then_some(atlas.image.id());
        // Binding arrays also serve the transparent and volumetric passes.
        // An explicit record number allows preceding entries for the medium.
        let tag = if atlas.array {
            0x8000_0000 | i as u32
        } else {
            0
        };
        table.insert_decal(
            entity,
            [image, None, None, None],
            Mat4::IDENTITY,
            Vec3::ZERO,
            0.,
            tag,
        );
    }
}
