//! How the height painted on an object is shown, and baking it into its geometry.
//!
//! See the README next to this file.

#[cfg(feature = "sculpting")]
mod bake;
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) use bake::Source as BakeSource;
mod display;
#[cfg(all(test, feature = "sculpting", feature = "atmosphere"))]
mod passage_tests;
#[cfg(all(test, feature = "sculpting"))]
mod picture_tests;
#[cfg(all(test, feature = "sculpting", feature = "atmosphere"))]
mod tests;

#[cfg(all(feature = "sculpting", feature = "atmosphere"))]
pub(crate) use bake::Baked;
#[cfg(feature = "sculpting")]
pub(crate) use bake::PutAway;
pub(crate) use display::{
    Displaced, Editors, HeightPiece, raycast, seen, seen_above, show_displaced,
};
#[cfg(feature = "sculpting")]
pub(crate) use display::{Made, show_made, vertices};

use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::MeshPaintingResource;
use crate::painted_relief::PaintedRelief;
use crate::{OutboundUiMessages, PaintMode};
use bevy::ecs::change_detection::Tick;
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, PaintedHeightCommand, PaintedHeightInfo, PaintedHeightSettings};

/// How an object shows its painted height. Objects without it use the default.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PaintedHeight(pub PaintedHeightSettings);

/// Triangles that baking offers whatever the texture holds. The amount is not limited
/// otherwise: baking is refused only when there is no memory for the result.
#[cfg(feature = "sculpting")]
const ALWAYS_OFFERED: usize = 24_000_000;
#[cfg(not(feature = "sculpting"))]
const ALWAYS_OFFERED: usize = 0;
/// Triangles for each texel beyond which finer geometry cannot show more.
const OFFERED_PER_TEXEL: usize = 4;
/// Most splits offered.
const MOST_SPLITS: u32 = 12;

/// What interfaces were told last. Nothing before one asks.
#[derive(Resource, Default)]
struct Told {
    wanted: bool,
    last: Option<Option<PaintedHeightInfo>>,
    /// Counted for this object with this mesh.
    faces: Option<(Counted, Faces)>,
}
/// An object, its mesh, when it got that, and how many vertices and triangles it has.
type Counted = (Entity, AssetId<Mesh>, Tick, (usize, usize));

pub(crate) struct PaintedHeightPlugin;

impl Plugin for PaintedHeightPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Told>().add_systems(PostUpdate, publish);
        #[cfg(feature = "sculpting")]
        app.init_resource::<bake::Baking>()
            .add_systems(PostUpdate, bake::finish.before(publish));
    }
}

/// The settings of an object.
pub(crate) fn settings(world: &World, object: Entity) -> PaintedHeightSettings {
    world
        .get::<PaintedHeight>(object)
        .map_or_else(Default::default, |own| own.0)
}

/// Whether an object, or anything else in the world, is taken over by a mode that
/// shows its geometry in its own way.
fn edited(world: &World) -> Option<Entity> {
    #[cfg(feature = "sculpting")]
    if let Some(entity) = world
        .get_resource::<crate::SculptState>()
        .filter(|state| state.active)
        .and_then(|state| state.target_entity)
    {
        return Some(entity);
    }
    #[cfg(feature = "mesh_editing")]
    if let Some(entity) = world
        .get_resource::<crate::MeshEditState>()
        .and_then(|state| state.target_entity)
    {
        return Some(entity);
    }
    let _ = world;
    None
}

/// The object that commands work on: the one being edited or painted, otherwise the
/// only selected one.
fn current(world: &mut World) -> Option<Entity> {
    if let Some(entity) = edited(world) {
        return Some(entity);
    }
    if let Some(mode) = world.get_resource::<PaintMode>().filter(|mode| mode.active) {
        return mode.direct_target;
    }
    #[cfg(feature = "selection")]
    {
        let mut selected = world.query_filtered::<Entity, With<crate::Selected>>();
        let mut selected = selected.iter(world);
        selected.next().filter(|_| selected.next().is_none())
    }
    #[cfg(not(feature = "selection"))]
    None
}

pub(crate) fn dispatch(world: &mut World, command: &PaintedHeightCommand) {
    let done = match *command {
        PaintedHeightCommand::GetState => {
            let mut told = world.get_resource_or_init::<Told>();
            told.wanted = true;
            told.last = None;
            Ok(())
        }
        PaintedHeightCommand::Set(next) => set(world, next),
        #[cfg(feature = "sculpting")]
        PaintedHeightCommand::Bake {
            splits,
            keep_height,
        } => match current(world) {
            Some(object) => bake::start(world, object, splits, keep_height),
            None => Err("Select one object to bake its painted height.".into()),
        },
        #[cfg(not(feature = "sculpting"))]
        PaintedHeightCommand::Bake { .. } => Err("This version cannot change geometry.".into()),
    };
    if let Err(message) = done {
        report(world, message);
    }
}

fn report(world: &mut World, message: String) {
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::Error {
            code: "painted_height".into(),
            message,
        });
    }
}

fn set(world: &mut World, next: PaintedHeightSettings) -> Result<(), String> {
    if !next.is_valid() {
        let most = PaintedHeightSettings::MOST;
        return Err(format!("The amount lies between -{most} and {most}."));
    }
    let object = current(world).ok_or("Select one object to change how its height is shown.")?;
    if world.get::<Mesh3d>(object).is_none() {
        return Err("Only objects have painted height.".into());
    }
    if settings(world, object) == next {
        return Ok(());
    }
    let before = world.get::<PaintedHeight>(object).copied();
    world.entity_mut(object).insert(PaintedHeight(next));
    #[cfg(feature = "atmosphere")]
    {
        use crate::look::{Change, Subject, record};
        let before = Change::PaintedHeight(object, before);
        record(world, Subject::PaintedHeight(object), before);
    }
    #[cfg(not(feature = "atmosphere"))]
    let _ = before;
    Ok(())
}

/// Give an object the settings of before, and return those it had.
#[cfg(feature = "atmosphere")]
pub(crate) fn exchange(world: &mut World, object: Entity, height: &mut Option<PaintedHeight>) {
    if let Ok(mut object) = world.get_entity_mut(object) {
        let now = object.take::<PaintedHeight>();
        if let Some(before) = std::mem::replace(height, now) {
            object.insert(before);
        }
    }
}

/// Whether undoing or redoing in Paint mode comes to a bake. That is a step of the
/// scene, but the history of the paint starts anew with it, so it follows once there is
/// nothing left on the paint's side.
pub(crate) fn bake_is_next(world: &World, object: Entity, redo: bool) -> bool {
    #[cfg(all(feature = "sculpting", feature = "atmosphere"))]
    return edited(world) != Some(object) && crate::look::bake_is_next(world, object, redo);
    #[cfg(not(all(feature = "sculpting", feature = "atmosphere")))]
    {
        let _ = (world, object, redo);
        false
    }
}

/// Undo or redo the bake that [`bake_is_next`] found.
pub(crate) fn exchange_bake(world: &mut World, object: Entity, redo: bool) -> bool {
    if !bake_is_next(world, object, redo) {
        return false;
    }
    #[cfg(all(feature = "sculpting", feature = "atmosphere"))]
    return match redo {
        true => crate::look::redo(world),
        false => crate::look::undo(world),
    };
    #[cfg(not(all(feature = "sculpting", feature = "atmosphere")))]
    false
}

/// Everything interfaces show about the current object.
fn info(world: &mut World) -> Option<PaintedHeightInfo> {
    let object = current(world)?;
    let known = known_faces(world, object);
    let paintable = world.get::<PaintableMesh>(object)?;
    let painting = world.get_resource::<MeshPaintingResource>()?;
    let layers = painting.uv_layers(paintable.mesh_id)?;
    let texels = world
        .get::<PaintedRelief>(object)
        .map_or(0, |painted| painted.relief.texels());
    let most = ALWAYS_OFFERED.max(texels.saturating_mul(OFFERED_PER_TEXEL));
    let faces: Vec<usize> = (0..MOST_SPLITS)
        .map_while(|splits| known.after(splits))
        .enumerate()
        .take_while(|(splits, faces)| *splits == 0 || *faces <= most)
        .map(|(_, faces)| faces)
        .collect();
    let detailed = faces.iter().position(|faces| *faces >= texels);
    let detailed = detailed.unwrap_or(faces.len() - 1);
    let name = world.get::<Name>(object).map_or("Object", |n| n.as_str());
    let displaced = world.get::<Displaced>(object);
    let making = displaced.is_some_and(Displaced::is_making);
    #[cfg(feature = "sculpting")]
    let baking = bake::busy(world, object);
    #[cfg(not(feature = "sculpting"))]
    let baking = None;
    Some(PaintedHeightInfo {
        object: name.to_owned(),
        settings: settings(world, object),
        painted: layers.document().has_height(),
        // One step beyond what the texture can fill is enough to choose from.
        faces: faces.iter().copied().take(detailed + 2).collect(),
        detailed: detailed as u32,
        shown_faces: displaced.and_then(Displaced::face_count),
        busy: baking.or_else(|| making.then(|| "Displacing".into())),
    })
}

/// Triangles of an object, now and when every one is split some times.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Faces {
    now: usize,
    /// Splitting is not possible while a lower level of detail is shown.
    split_once: Option<usize>,
}

impl Faces {
    fn triangles(now: usize, possible: bool) -> Self {
        Self {
            now,
            split_once: now.checked_mul(4).filter(|_| possible),
        }
    }

    #[cfg(feature = "mesh_editing")]
    fn polygons(mesh: &painting::poly_mesh::PolyMesh) -> Self {
        Self {
            now: mesh.triangle_count(),
            split_once: Some(painting::displacement::triangles_when_divided(mesh)),
        }
    }

    /// `None` if that is too many to count, or not possible.
    fn after(self, splits: u32) -> Option<usize> {
        match splits.checked_sub(1) {
            None => Some(self.now),
            Some(further) => {
                let times = 1usize.checked_shl(further.checked_mul(2)?)?;
                self.split_once?.checked_mul(times)
            }
        }
    }
}

fn faces(world: &World, object: Entity) -> Faces {
    let split = Faces::triangles;
    #[cfg(feature = "sculpting")]
    if let Some(faces) = crate::sculpt_mode::face_count(world, object) {
        return split(faces, crate::sculpt_mode::at_highest_level(world));
    }
    let mesh = world.get::<Mesh3d>(object);
    let meshes = world.get_resource::<Assets<Mesh>>();
    let Some(mesh) = mesh.and_then(|mesh| meshes?.get(&mesh.0)) else {
        return split(0, false);
    };
    #[cfg(feature = "mesh_editing")]
    if let Some(polygons) = world.get::<crate::ModelPolygons>(object)
        && let Some(polygons) = polygons.current(mesh)
    {
        return Faces::polygons(polygons);
    }
    #[cfg(feature = "sculpting")]
    let highest = world
        .get::<crate::sculpt_mode::SculptSurface>(object)
        .and_then(|surface| surface.current(mesh))
        .is_none_or(|mesh| mesh.level() + 1 == mesh.level_count());
    #[cfg(not(feature = "sculpting"))]
    let highest = true;
    split(triangles(mesh), highest)
}

fn triangles(mesh: &Mesh) -> usize {
    mesh.indices().map_or(mesh.count_vertices(), |i| i.len()) / 3
}

/// The same, without looking through the geometry again every frame.
fn known_faces(world: &mut World, object: Entity) -> Faces {
    #[cfg(feature = "sculpting")]
    if crate::sculpt_mode::face_count(world, object).is_some() {
        return faces(world, object);
    }
    let of = world.get_entity(object).ok().and_then(|object| {
        let handle = object.get_ref::<Mesh3d>()?;
        let mesh = world.get_resource::<Assets<Mesh>>()?.get(&handle.0)?;
        let changed = handle.last_changed();
        let size = (mesh.count_vertices(), triangles(mesh));
        Some((object.id(), handle.id(), changed, size))
    });
    if let Some((known, faces)) = world.resource::<Told>().faces
        && Some(known) == of
    {
        return faces;
    }
    let faces = faces(world, object);
    world.resource_mut::<Told>().faces = of.map(|of| (of, faces));
    faces
}

/// Tell interfaces when something they show has changed.
fn publish(world: &mut World) {
    if !world.resource::<Told>().wanted {
        return;
    }
    let now = info(world);
    if world.resource::<Told>().last.as_ref() == Some(&now) {
        return;
    }
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::PaintedHeightChanged {
            object: now.clone(),
        });
        world.resource_mut::<Told>().last = Some(now);
    }
}

/// The settings of an object for its project file, unless they are the usual ones.
pub(crate) fn saved(world: &World, object: Entity) -> Option<PaintedHeightSettings> {
    let settings = settings(world, object);
    (settings != PaintedHeightSettings::default()).then_some(settings)
}

#[cfg(all(feature = "sculpting", feature = "atmosphere"))]
pub(crate) fn baking(world: &World, object: Entity) -> bool {
    bake::busy(world, object).is_some()
}
