//! Texture layouts of surfaces that a whole-object operation replaced.
//!
//! Remeshing makes new triangles without texture coordinates, and mirroring puts two
//! places of the surface on the same texels. Both get a layout of their own. Paint
//! follows the layout of the current surface: it is carried over once, and undoing
//! the operation brings the earlier paint back unchanged.

use super::{SculptSurface, SculptingData};
use crate::painted_height::PutAway;
use crate::uv_layer_scene::PlacedPaint;
pub(super) use crate::uv_layer_scene::texture_size;
use bevy::prelude::*;
use painting::Slopes;
use painting::surface_fill::carry_map;
use painting::surface_mesh::SurfaceMesh;
use painting::{surface_brush::SurfaceAtlas, unwrap::unwrap_polygons};
use sculpting::ChunkedMesh;
use std::collections::HashMap;
use std::sync::Arc;

/// Where the texels of a new layout were in the one before.
pub(super) struct Carried {
    pub from: u32,
    size: (u32, u32),
    places: Vec<Vec2>,
    /// The new layout, and where its charts end.
    layout: u32,
    slopes: Arc<Slopes>,
}

/// How paint gets from one layout to the next one and back.
enum Passage {
    /// Its texels are still to be moved.
    Carry(Carried),
    /// The paint of the side that is not shown.
    Paint(PlacedPaint),
    /// The texels stay, but the height that became geometry is still to be put away,
    /// or only hidden.
    Bake { keep: bool },
    /// What that changed, for the side that is not shown.
    Baked(PutAway),
}

/// Paint of the sculpted object by texture layout. The layouts of a session form a
/// line, like the steps of its history, along which the paint moves step by step.
#[derive(Default)]
pub(crate) struct Layouts {
    /// Layout that the object's paint belongs to at present.
    shown: u32,
    newest: u32,
    /// The layout that each one came from, and the way between the two.
    steps: HashMap<u32, (u32, Passage)>,
    /// A layout the paint could not be moved to.
    refused: Option<u32>,
}

impl Layouts {
    pub fn starting_with(layout: u32) -> Self {
        Self {
            shown: layout,
            newest: layout,
            ..default()
        }
    }
    /// A number that no surface of this session has.
    pub fn next(&mut self) -> u32 {
        self.newest += 1;
        self.newest
    }
    /// The layout that the paint belongs to.
    pub fn shown(&self) -> u32 {
        self.shown
    }
    pub(super) fn arrive(&mut self, carried: Carried, height: &mut super::height::SculptHeight) {
        height.borders(carried.layout, carried.slopes.clone());
        self.add(carried.layout, carried.from, Passage::Carry(carried));
    }
    /// The surface of `layout` holds the height that was painted before.
    pub(super) fn baked(&mut self, layout: u32, from: u32, keep: bool) {
        self.add(layout, from, Passage::Bake { keep });
    }
    fn add(&mut self, layout: u32, from: u32, passage: Passage) {
        // Whatever was undone cannot come back any more.
        let line = self.line(from);
        self.steps.retain(|step, _| line.contains(step));
        self.steps.insert(layout, (from, passage));
    }
    /// A layout and those it came from, the newest first.
    fn line(&self, layout: u32) -> Vec<u32> {
        let before = |layout: &u32| self.steps.get(layout).map(|(from, _)| *from);
        std::iter::successors(Some(layout), before).collect()
    }
    /// The next step from the shown layout to another one: the layout it belongs to and
    /// the one it leads to.
    fn step_to(&self, layout: u32) -> Option<(u32, u32)> {
        if self.line(self.shown).contains(&layout) {
            return Some((self.shown, self.steps.get(&self.shown)?.0));
        }
        let line = self.line(layout);
        let at = line.iter().position(|step| *step == self.shown)?;
        let next = *line.get(at.checked_sub(1)?)?;
        Some((next, next))
    }
}

/// The surface as the painting tools see it. Faces keep their order.
pub(super) fn painted(surface: sculpting::chunking::SurfaceMesh) -> Option<SurfaceMesh> {
    SurfaceMesh::from_joined(surface.positions, surface.triangles, surface.uvs).ok()
}

/// Texture coordinates that give every triangle texels of its own and keep four-sided
/// faces whole.
fn coordinates(
    mut surface: sculpting::chunking::SurfaceMesh,
    (width, height): (u32, u32),
) -> Option<Vec<[Vec2; 3]>> {
    surface.uvs.clear();
    let polygons = match surface.has_quads() {
        true => surface.polygons().of_triangle,
        false => Vec::new(),
    };
    Some(unwrap_polygons(&painted(surface)?, &polygons, width, height)?.uvs)
}

/// Give the result of an operation on `before` a layout in which every triangle has
/// its own texels. `None` if there was no layout to follow; an error if the new
/// surface does not fit into the texture.
pub(super) fn lay_out(
    before: &ChunkedMesh,
    after: &ChunkedMesh,
    size: (u32, u32),
    layout: u32,
) -> Result<Option<(ChunkedMesh, Carried)>, String> {
    let mut surface = after.surface();
    // Mirroring keeps the coordinates, so they tell exactly where paint comes from.
    let source = match surface.uvs.is_empty() {
        true => before.surface(),
        false => surface.clone(),
    };
    if source.uvs.is_empty() {
        return Ok(None);
    }
    let failed = || "its paint cannot be kept, the new surface is too fragmented".to_string();
    let source = painted(source).ok_or_else(failed)?;
    surface.uvs = coordinates(surface.clone(), size).ok_or_else(failed)?;
    let atlas = painted(surface.clone())
        .and_then(|mesh| SurfaceAtlas::new(Arc::new(mesh), size.0, size.1))
        .ok_or_else(failed)?;
    let places = carry_map(&source, &atlas);
    let mut mesh = surface
        .into_chunks(after.config.clone())
        .map_err(|e| e.to_string())?;
    sculpting::validate_sculpt_surface(&mesh).map_err(|e| e.to_string())?;
    mesh.uv_layout = layout;
    let carried = Carried {
        from: before.uv_layout,
        size,
        places,
        layout,
        slopes: Arc::new(painting::relief::slopes_of(&atlas)),
    };
    Ok(Some((mesh, carried)))
}

/// The same correspondence used by the editor, without its display caches
/// or interactive history. A surface with no previous coordinates still needs
/// a usable atlas when an agent paints it after a rebuild.
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) fn rebuild_layout(
    before: &ChunkedMesh,
    after: &ChunkedMesh,
    size: (u32, u32),
) -> Result<(ChunkedMesh, Option<Vec<Vec2>>), String> {
    let layout = before
        .uv_layout
        .checked_add(1)
        .ok_or("No texture layout identifiers remain")?;
    if let Some((mesh, carried)) = lay_out(before, after, size, layout)? {
        return Ok((mesh, Some(carried.places)));
    }
    let mut surface = after.surface();
    surface.uvs = coordinates(surface.clone(), size)
        .ok_or("The rebuilt mesh could not be unwrapped at this texture size")?;
    let mut mesh = surface
        .into_chunks(after.config.clone())
        .map_err(|e| e.to_string())?;
    mesh.uv_layout = layout;
    Ok((mesh, None))
}

/// Give a sculpted object with detail levels or four-sided faces new texture
/// coordinates without losing those. All levels share them, so that paint stays in
/// place whichever is shown. Return `None` for a non-sculpted mesh.
pub(crate) fn lay_out_levels(
    world: &mut World,
    entity: Entity,
    size: (u32, u32),
) -> Option<Result<(), String>> {
    let handle = &world.get::<Mesh3d>(entity)?.0;
    let asset = world.resource::<Assets<Mesh>>().get(handle)?;
    let mesh = world.get::<SculptSurface>(entity)?.current(asset)?;
    let laid_out = match mesh.lowest_level() {
        Some(lowest) => {
            coordinates(lowest, size).and_then(|uvs| mesh.with_uvs_by_lowest_level(uvs))
        }
        None => {
            let mut surface = mesh.surface();
            coordinates(surface.clone(), size).and_then(|uvs| {
                surface.uvs = uvs;
                let mut laid_out = surface.into_chunks(mesh.config.clone()).ok()?;
                laid_out.uv_layout = mesh.uv_layout.checked_add(1)?;
                Some(laid_out)
            })
        }
    };
    let Some(mesh) = laid_out else {
        let message = "This object's geometry is too fragmented to unwrap for painting.";
        return Some(Err(message.into()));
    };
    let asset = mesh.to_bevy_mesh();
    let surface = SculptSurface::new(mesh, &asset);
    let handle = world.resource_mut::<Assets<Mesh>>().add(asset);
    world.entity_mut(entity).insert((Mesh3d(handle), surface));
    Some(Ok(()))
}

/// Whether an object has sculpted levels above the shown one.
pub(crate) fn has_finer_levels(world: &World, entity: Entity) -> bool {
    let surface = world.get::<SculptSurface>(entity);
    surface.is_some_and(|s| s.mesh().level() + 1 < s.mesh().level_count())
}

/// What the levels above the shown one add to it, as height for each texel.
pub(crate) fn finer_height(
    world: &World,
    entity: Entity,
    atlas: &SurfaceAtlas,
) -> Result<Vec<f32>, String> {
    let mesh = world
        .get::<Mesh3d>(entity)
        .and_then(|mesh| world.resource::<Assets<Mesh>>().get(&mesh.0))
        .and_then(|asset| world.get::<SculptSurface>(entity)?.current(asset))
        .ok_or("The shape of this object changed since it was sculpted.")?;
    level_height(mesh, atlas)
}

/// Bake the levels above the active mesh into a signed local height field.
pub(crate) fn level_height(mesh: &ChunkedMesh, atlas: &SurfaceAtlas) -> Result<Vec<f32>, String> {
    if mesh.level() + 1 >= mesh.level_count() {
        return Err("Add levels in Sculpt, work on the fine ones, then show a lower one.".into());
    }
    let fine = sculpting::levels::relief(mesh, mesh.level_count() - 1, mesh.level())
        .map_err(|e| e.to_string())?;
    let lower = &fine.lower;
    if lower.uvs.is_empty() {
        return Err("This object has no texture layout yet. Paint on it first.".into());
    }
    Ok(painting::relief::bake(
        atlas,
        &lower.triangles,
        &lower.uvs,
        &fine.heights,
    ))
}

/// Make the object's paint match the layout of its current surface.
pub(super) fn follow(world: &mut World) {
    let target = world
        .get_resource::<super::SculptState>()
        .and_then(|state| state.target_entity);
    let Some(mut data) = world.get_resource_mut::<SculptingData>() else {
        return;
    };
    let Some(layout) = data.chunked_mesh.as_ref().map(|mesh| mesh.uv_layout) else {
        return;
    };
    let layouts = &mut data.layouts;
    if layout == layouts.shown {
        layouts.refused = None;
        return;
    }
    let Some(entity) = target.filter(|_| layouts.refused != Some(layout)) else {
        return;
    };
    while world.resource::<SculptingData>().layouts.shown != layout {
        if let Err(message) = step(world, entity, layout) {
            world.resource_mut::<SculptingData>().layouts.refused = Some(layout);
            return super::operations::refuse(
                world,
                format!("The paint of this object could not follow its new surface. {message}"),
            );
        }
    }
}

/// Move the paint one step along the line towards a layout.
fn step(world: &mut World, entity: Entity, layout: u32) -> Result<(), String> {
    let layouts = &mut world.resource_mut::<SculptingData>().layouts;
    let (of, next) = layouts.step_to(layout).ok_or("It has no place there.")?;
    let (from, passage) = layouts.steps.remove(&of).ok_or("It has no place there.")?;
    let (passage, done) = pass(world, entity, passage);
    let layouts = &mut world.resource_mut::<SculptingData>().layouts;
    layouts.steps.insert(of, (from, passage));
    done.map(|()| layouts.shown = next)
}

/// Bring the paint to the other side of a step. What is returned leads back, or is as
/// before if that failed.
fn pass(world: &mut World, entity: Entity, mut passage: Passage) -> (Passage, Result<(), String>) {
    let moved = match &mut passage {
        Passage::Carry(carried) => PlacedPaint::take(world, entity).and_then(|paint| {
            let next = paint.carried(world, carried.size, &carried.places)?;
            next.put(world, entity)?;
            Ok(Passage::Paint(paint))
        }),
        Passage::Paint(known) => PlacedPaint::take(world, entity).and_then(|paint| {
            known.put(world, entity)?;
            Ok(Passage::Paint(paint))
        }),
        Passage::Bake { keep } => PutAway::perform(world, entity, *keep).map(Passage::Baked),
        Passage::Baked(away) => match away.exchange(world, entity) {
            Ok(()) => return (passage, Ok(())),
            Err(message) => Err(message),
        },
    };
    match moved {
        Ok(back) => (back, Ok(())),
        Err(message) => (passage, Err(message)),
    }
}
