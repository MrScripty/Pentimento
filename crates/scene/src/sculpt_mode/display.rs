//! What the scene shows of the sculpted surface.
//!
//! While sculpting, the target's own mesh is hidden and every chunk of the surface
//! has an entity below the target, so a stroke uploads only the chunks it touches.
//! Transform and visibility come from the target. If the target is selected, the
//! chunks take part in its outline as well. The look chosen for sculpting belongs
//! to these entities; the target's material never changes.

use super::shading::{SculptLook, SculptMaterial, ShownRelief, with_relief};
use super::{SculptState, SculptingData};
use crate::edit_mode::{ShownHeight, layers_of};
use crate::outline::{EntityIdMaterial, IdBufferMirror};
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::system::SystemParam;
use bevy::picking::prelude::Pickable;
use bevy::prelude::*;
use pentimento_ipc::SculptShading;
use sculpting::{ChunkId, Displacement};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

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

/// What the chunks look like.
#[derive(Default)]
struct Look {
    shading: SculptShading,
    wireframe: bool,
    relief: ShownRelief,
    material: ChunkMaterial,
}

#[derive(Clone, Default, PartialEq)]
enum ChunkMaterial {
    #[default]
    None,
    /// The object's own.
    Own(Handle<StandardMaterial>),
    /// A copy of it with painted height, and the original.
    Relief(Handle<SculptMaterial>, Handle<StandardMaterial>),
    Look(Handle<SculptLook>),
}

/// The materials that chunks can have. Any of them may be missing in tests.
#[derive(SystemParam)]
pub(super) struct Materials<'w> {
    own: Option<Res<'w, Assets<StandardMaterial>>>,
    relief: Option<ResMut<'w, Assets<SculptMaterial>>>,
    looks: Option<ResMut<'w, Assets<SculptLook>>>,
}

/// Entities that currently show the surface.
#[derive(Default)]
pub(crate) struct ChunkDisplay {
    chunks: BTreeMap<ChunkId, ShownChunk>,
    look: Look,
    /// Painted height that moves the chunks.
    displacement: Option<Arc<Displacement>>,
    /// Layers of the target, which is hidden while its chunks are shown.
    layers: Option<RenderLayers>,
    /// A preview is shown in place of the chunks.
    covered: bool,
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

    /// Hide the surface while a preview is shown in its place, or show it again.
    pub fn cover(&mut self, covered: bool, commands: &mut Commands) {
        if std::mem::replace(&mut self.covered, covered) == covered {
            return;
        }
        let visibility = match covered {
            true => Visibility::Hidden,
            false => Visibility::Inherited,
        };
        for shown in self.chunks.values() {
            commands.entity(shown.entity).try_insert(visibility);
        }
    }

    /// Give the entities of new chunks, or of all if the choice changed, their look.
    /// `own_changed` says that the object's material was edited.
    fn apply_look(
        &mut self,
        state: &SculptState,
        added: &[Entity],
        (own, own_changed): (&MeshMaterial3d<StandardMaterial>, bool),
        relief: &ShownRelief,
        materials: &mut Materials,
        commands: &mut Commands,
    ) {
        let same = self.look.shading == state.shading && self.look.relief == *relief;
        let known = match &self.look.material {
            ChunkMaterial::Own(known) => *known == own.0,
            ChunkMaterial::Relief(_, known) => *known == own.0 && !own_changed,
            ChunkMaterial::Look(_) => true,
            ChunkMaterial::None => false,
        };
        let material = match same && known {
            true => self.look.material.clone(),
            false => self.material(state.shading, own, relief, materials),
        };
        let all = self.look.material != material || self.look.wireframe != state.wireframe;
        self.look = Look {
            shading: state.shading,
            wireframe: state.wireframe,
            relief: relief.clone(),
            material,
        };
        let every = self.chunks.values().map(|shown| shown.entity);
        let entities: Vec<_> = match all {
            true => every.collect(),
            false => added.to_vec(),
        };
        for entity in entities {
            let mut entity = commands.entity(entity);
            if all {
                entity
                    .remove::<MeshMaterial3d<StandardMaterial>>()
                    .remove::<MeshMaterial3d<SculptMaterial>>()
                    .remove::<MeshMaterial3d<SculptLook>>();
            }
            match self.look.material.clone() {
                ChunkMaterial::None => &mut entity,
                ChunkMaterial::Own(own) => entity.insert(MeshMaterial3d(own)),
                ChunkMaterial::Relief(relief, _) => entity.insert(MeshMaterial3d(relief)),
                ChunkMaterial::Look(look) => entity.insert(MeshMaterial3d(look)),
            };
            #[cfg(feature = "wireframe")]
            if state.wireframe {
                entity.insert(bevy::pbr::wireframe::Wireframe);
            } else {
                entity.remove::<bevy::pbr::wireframe::Wireframe>();
            }
        }
    }

    /// The material for a look. One that is in use already is changed where it is, so
    /// moving a slider does not touch the entities.
    fn material(
        &self,
        shading: SculptShading,
        own: &MeshMaterial3d<StandardMaterial>,
        relief: &ShownRelief,
        materials: &mut Materials,
    ) -> ChunkMaterial {
        if let Some(look) = SculptLook::of(shading, relief)
            && let Some(looks) = &mut materials.looks
        {
            if let ChunkMaterial::Look(known) = &self.look.material
                && let Some(mut asset) = looks.get_mut(known)
            {
                *asset = look;
                return self.look.material.clone();
            }
            return ChunkMaterial::Look(looks.add(look));
        }
        let original = own.0.clone();
        let original_material = materials.own.as_ref().and_then(|all| all.get(&own.0));
        let copy = original_material.and_then(|own| with_relief(own, relief));
        let (Some(material), Some(assets)) = (copy, &mut materials.relief) else {
            return ChunkMaterial::Own(original);
        };
        if let ChunkMaterial::Relief(known, _) = &self.look.material
            && let Some(mut asset) = assets.get_mut(known)
        {
            *asset = material;
            return ChunkMaterial::Relief(known.clone(), original);
        }
        ChunkMaterial::Relief(assets.add(material), original)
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
#[allow(clippy::too_many_arguments)]
pub(super) fn show_sculpted_surface(
    state: Res<SculptState>,
    mut data: ResMut<SculptingData>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: Materials,
    // Missing in tests, whose materials never change.
    edited: Option<MessageReader<AssetEvent<StandardMaterial>>>,
    targets: Query<(
        &MeshMaterial3d<StandardMaterial>,
        Option<&RenderLayers>,
        ShownHeight,
    )>,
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
    let Ok((material, layers, height)) = targets.get(target) else {
        return;
    };
    let display = &mut data.display;
    let mut added = Vec::new();
    let edited: Vec<_> =
        edited.map_or_else(Vec::new, |mut edited| edited.read().cloned().collect());
    let edited = edited
        .iter()
        .any(|event| event.is_modified(material.0.id()));
    let mut sculpted = mesh.chunks.values().any(|chunk| chunk.dirty);
    let mut changed = Vec::new();
    if let Some(first) = data.first.take() {
        sculpted = true;
        display.displacement = first.displacement;
        changed = first.meshes;
        // Something may have changed the surface before its first frame.
        changed.retain(|(id, _)| mesh.chunks.contains_key(id));
    }
    let displacement = &data.displacement;
    if display.displacement.as_ref().map(Arc::as_ptr) != displacement.as_ref().map(Arc::as_ptr) {
        display.displacement.clone_from(displacement);
        mesh.chunks.values_mut().for_each(|c| c.mark_moved());
    }
    if mesh.chunks.values().any(|chunk| chunk.dirty) {
        let newer = mesh.take_changed_meshes_moved(displacement.as_deref());
        let ids: BTreeSet<ChunkId> = newer.iter().map(|(id, _)| *id).collect();
        changed.retain(|(id, _)| !ids.contains(id));
        changed.extend(newer);
    }
    if !changed.is_empty() || sculpted {
        if display.chunks.is_empty() {
            display.layers = layers_of(target, layers, height, &mut commands);
            commands.entity(target).insert(RenderLayers::none());
        }
        // No tool reads these meshes, and marking them would let every tool look at its own.
        let meshes = meshes.bypass_change_detection();
        for (id, changed) in changed {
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
        // Painted height leaves the geometry as it is.
        data.geometry_revision += u64::from(sculpted);
    }
    let own = (material, edited);
    display.apply_look(
        &state,
        &added,
        own,
        &data.relief,
        &mut materials,
        &mut commands,
    );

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
