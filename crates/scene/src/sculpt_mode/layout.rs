//! Texture layouts of surfaces that a whole-object operation replaced.
//!
//! Remeshing makes new triangles without texture coordinates, and mirroring puts two
//! places of the surface on the same texels. Both get a layout of their own. Paint
//! follows the layout of the current surface: it is carried over once, and undoing
//! the operation brings the earlier paint back unchanged.

use super::{SculptSurface, SculptingData};
use crate::uv_layer_scene::PlacedPaint;
pub(super) use crate::uv_layer_scene::texture_size;
use bevy::prelude::*;
use painting::surface_fill::carry_map;
use painting::surface_mesh::SurfaceMesh;
use painting::{surface_brush::SurfaceAtlas, unwrap::unwrap_polygons};
use sculpting::ChunkedMesh;
use std::collections::HashMap;
use std::sync::Arc;

/// Where the texels of a new layout were in the one before.
pub(super) struct Carried {
    from: u32,
    size: (u32, u32),
    places: Vec<Vec2>,
}

/// Paint of the sculpted object by texture layout.
#[derive(Default)]
pub(crate) struct Layouts {
    /// Layout that the object's paint belongs to at present.
    shown: u32,
    newest: u32,
    carried: Option<Carried>,
    /// A layout the paint could not be moved to.
    refused: Option<u32>,
    /// Paint of the layouts shown before, for undoing.
    left: HashMap<u32, PlacedPaint>,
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
    pub(super) fn arrive(&mut self, carried: Carried) {
        self.carried = Some(carried);
    }
}

/// The surface as the painting tools see it. Faces keep their order.
fn painted(surface: sculpting::chunking::SurfaceMesh) -> Option<SurfaceMesh> {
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
    };
    Ok(Some((mesh, carried)))
}

/// Give a sculpted object with detail levels or four-sided faces new texture
/// coordinates without losing those. All levels share them, so that paint stays in
/// place whichever is shown. `None` if the object has neither.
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
        None if mesh.quad_count() > 0 => {
            let mut surface = mesh.surface();
            coordinates(surface.clone(), size).and_then(|uvs| {
                surface.uvs = uvs;
                let mut laid_out = surface.into_chunks(mesh.config.clone()).ok()?;
                laid_out.uv_layout = mesh.uv_layout.wrapping_add(1);
                Some(laid_out)
            })
        }
        None => return None,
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
    let shown = layouts.shown;
    let carried = layouts.carried.take().filter(|c| c.from == shown);
    let known = layouts.left.remove(&layout);
    let moved = PlacedPaint::take(world, entity).and_then(|paint| {
        let next = match (known, carried) {
            (Some(known), _) => known,
            (None, Some(carried)) => paint.carried(world, carried.size, &carried.places)?,
            (None, None) => return Err("It has no place there.".into()),
        };
        next.put(world, entity)?;
        Ok(paint)
    });
    let layouts = &mut world.resource_mut::<SculptingData>().layouts;
    match moved {
        Ok(paint) => {
            layouts.shown = layout;
            layouts.left.insert(shown, paint);
        }
        Err(message) => {
            layouts.refused = Some(layout);
            super::operations::refuse(
                world,
                format!("The paint of this object could not follow its new surface. {message}"),
            );
        }
    }
}
