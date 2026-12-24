//! What the scene shows of the sculpted surface.
//!
//! While sculpting, the target's own mesh is hidden and every chunk of the surface
//! has an entity below the target, so a stroke uploads only the chunks it touches.
//! Transform and visibility come from the target. If the target is selected, the
//! chunks take part in its outline as well. The look chosen for sculpting belongs
//! to these entities; the target's material never changes.

use super::shading::SculptLook;
use super::{SculptState, SculptingData};
use crate::outline::{EntityIdMaterial, IdBufferMirror};
use bevy::camera::visibility::RenderLayers;
use bevy::picking::prelude::Pickable;
use bevy::prelude::*;
use pentimento_ipc::SculptShading;
use sculpting::ChunkId;
use std::collections::BTreeMap;

/// Shows a part of the sculpted surface. Such entities are not scene objects.
#[derive(Component)]
pub(crate) struct SculptChunkDisplay;

struct ShownChunk {
    mesh: Handle<Mesh>,
    entity: Entity,
    /// Its triangles lie in pairs that make four-sided faces, so a wireframe leaves
    /// their diagonals out.
    quads: bool,
}

/// Entities that currently show the surface.
#[derive(Default)]
pub(crate) struct ChunkDisplay {
    chunks: BTreeMap<ChunkId, ShownChunk>,
    /// Look and wireframe of the chunks.
    look: (SculptShading, bool),
    /// Layers of the target, which is hidden while its chunks are shown.
    layers: Option<RenderLayers>,
    /// Outline mirror of the target, and its counterparts for the chunks.
    outline: Option<(Entity, BTreeMap<ChunkId, Entity>)>,
}

impl ChunkDisplay {
    /// Remove the chunks and show the target's own mesh again.
    pub fn close(&mut self, target: Option<Entity>, commands: &mut Commands) {
        if self.chunks.is_empty() {
            return;
        }
        for shown in std::mem::take(&mut self.chunks).into_values() {
            commands.entity(shown.entity).try_despawn();
        }
        if let Some((mirror, outlines)) = self.outline.take() {
            for entity in outlines.into_values() {
                commands.entity(entity).try_despawn();
            }
            let mut mirror = commands.entity(mirror);
            mirror.try_insert(RenderLayers::layer(1));
        }
        if let Some(target) = target {
            let mut target = commands.entity(target);
            match self.layers.take() {
                Some(layers) => target.try_insert(layers),
                None => target.try_remove::<RenderLayers>(),
            };
        }
    }

    /// Give the entities of new chunks, or of all if the choice changed, their look.
    fn apply_look(
        &mut self,
        state: &SculptState,
        added: &[Entity],
        own: &MeshMaterial3d<StandardMaterial>,
        looks: Option<ResMut<Assets<SculptLook>>>,
        commands: &mut Commands,
    ) {
        let wanted = (state.shading, state.wireframe);
        let entities: Vec<_> = if self.look == wanted {
            added.to_vec()
        } else {
            self.look = wanted;
            self.chunks.values().map(|shown| shown.entity).collect()
        };
        if entities.is_empty() {
            return;
        }
        let look = SculptLook::of(state.shading);
        let look = look.and_then(|look| Some(looks?.add(look)));
        for entity in entities {
            let mut entity = commands.entity(entity);
            match &look {
                Some(look) => entity
                    .remove::<MeshMaterial3d<StandardMaterial>>()
                    .insert(MeshMaterial3d(look.clone())),
                None => entity
                    .remove::<MeshMaterial3d<SculptLook>>()
                    .insert(own.clone()),
            };
            #[cfg(feature = "wireframe")]
            if state.wireframe {
                entity.insert(bevy::pbr::wireframe::Wireframe);
            } else {
                entity.remove::<bevy::pbr::wireframe::Wireframe>();
            }
        }
    }

    #[cfg(test)]
    pub fn meshes(&self) -> impl Iterator<Item = &Handle<Mesh>> {
        self.chunks.values().map(|shown| &shown.mesh)
    }
}

/// Draw the edges of faces or of triangles in a wireframe.
fn outline_faces(entity: &mut EntityCommands, quads: bool) {
    #[cfg(feature = "wireframe")]
    match quads {
        true => entity.insert(bevy::pbr::wireframe::WireframeTopology::Quads),
        false => entity.remove::<bevy::pbr::wireframe::WireframeTopology>(),
    };
    #[cfg(not(feature = "wireframe"))]
    let _ = (entity, quads);
}

/// Show the changed chunks of the sculpted surface.
pub(super) fn show_sculpted_surface(
    state: Res<SculptState>,
    mut data: ResMut<SculptingData>,
    mut meshes: ResMut<Assets<Mesh>>,
    looks: Option<ResMut<Assets<SculptLook>>>,
    targets: Query<(&MeshMaterial3d<StandardMaterial>, Option<&RenderLayers>)>,
    mirrors: Query<(Entity, &IdBufferMirror, &MeshMaterial3d<EntityIdMaterial>)>,
    mut commands: Commands,
) {
    if !state.active {
        return;
    }
    let data = &mut *data;
    let (Some(target), Some(mesh)) = (state.target_entity, &mut data.chunked_mesh) else {
        return;
    };
    let Ok((material, layers)) = targets.get(target) else {
        return;
    };
    let display = &mut data.display;
    let mut added = Vec::new();
    if mesh.chunks.values().any(|chunk| chunk.dirty) {
        if display.chunks.is_empty() {
            display.layers = layers.cloned();
            commands.entity(target).insert(RenderLayers::none());
        }
        for (id, changed) in mesh.take_changed_meshes() {
            let quads = mesh.chunks[&id].mesh.has_quads();
            if let Some(shown) = display.chunks.get_mut(&id) {
                if shown.quads != quads {
                    shown.quads = quads;
                    outline_faces(&mut commands.entity(shown.entity), quads);
                }
                // The handle keeps the ID in use, so this cannot fail.
                let _ = meshes.insert(shown.mesh.id(), changed);
                continue;
            }
            let shown = meshes.add(changed);
            let mut entity = commands.spawn((
                SculptChunkDisplay,
                ChildOf(target),
                Mesh3d(shown.clone()),
                Pickable::IGNORE,
            ));
            if let Some(layers) = &display.layers {
                entity.insert(layers.clone());
            }
            if quads {
                outline_faces(&mut entity, true);
            }
            let entity = entity.id();
            added.push(entity);
            let mesh = shown;
            let shown = ShownChunk {
                mesh,
                entity,
                quads,
            };
            display.chunks.insert(id, shown);
        }
        display.chunks.retain(|id, shown| {
            let kept = mesh.chunks.contains_key(id);
            if !kept {
                commands.entity(shown.entity).try_despawn();
            }
            kept
        });
        data.geometry_revision += 1;
    }
    display.apply_look(&state, &added, material, looks, &mut commands);

    let mirror = mirrors
        .iter()
        .find(|(_, mirror, _)| mirror.source == target);
    let Some((mirror, _, material)) = mirror else {
        // Its counterparts below it disappeared together with the mirror.
        display.outline = None;
        return;
    };
    if display
        .outline
        .as_ref()
        .is_none_or(|(old, _)| *old != mirror)
    {
        commands.entity(mirror).insert(RenderLayers::none());
        display.outline = Some((mirror, BTreeMap::new()));
    }
    let (_, outlines) = display.outline.as_mut().expect("just set");
    outlines.retain(|id, entity| {
        let kept = display.chunks.contains_key(id);
        if !kept {
            commands.entity(*entity).try_despawn();
        }
        kept
    });
    if outlines.len() < display.chunks.len() {
        for (id, shown) in &display.chunks {
            outlines.entry(*id).or_insert_with(|| {
                let entity = commands.spawn((
                    SculptChunkDisplay,
                    ChildOf(mirror),
                    Mesh3d(shown.mesh.clone()),
                    material.clone(),
                    RenderLayers::layer(1),
                    Pickable::IGNORE,
                ));
                entity.id()
            });
        }
    }
}
