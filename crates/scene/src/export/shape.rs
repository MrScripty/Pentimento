//! Objects whose painted height moves their surface on screen, written as they look.
//!
//! The scene only hands out what is shown. Joining it, and working out which slopes the
//! normal map still has to hold, happens with the rest of the export on its thread.

use super::Picture;
use crate::painted_height::Displaced;
use crate::painted_relief::{OwnRelief, PaintedRelief, vertices};
use bevy::prelude::*;
#[cfg(feature = "sculpting")]
use painting::HeightMap;
use painting::ShownSurface;
use painting::displacement::Whole;
use painting::relief::{Heights, Relief};
use rayon::prelude::*;
use std::sync::Arc;
use web_time::Instant;

/// Rows of the normal map worked out by one task.
const BAND: usize = 64;
/// Bytes for each texel of the new normal map while it is made.
const PER_TEXEL: u64 = 16;
/// Bytes for each triangle of a sculpted surface, which has to be taken apart first.
#[cfg(feature = "sculpting")]
const PER_FACE: u64 = 600;

/// A surface as it is before its height moves it.
struct Rest {
    surface: Arc<ShownSurface>,
    relief: Arc<Relief>,
    normals: Vec<[f32; 3]>,
    tangents: Vec<[f32; 4]>,
}

enum Source {
    /// The pieces on screen.
    Shown(Rest),
    /// A sculpted surface, which has no pieces of this kind.
    #[cfg(feature = "sculpting")]
    Sculpted(sculpting::ChunkedMesh, Arc<HeightMap>, f32),
}

/// The displaced surface of an object, still in parts.
pub(super) struct Shape {
    source: Source,
    size: (u32, u32),
    heights: Heights,
    own: OwnRelief,
}

/// Whether an object is shown with the shape that its painted height gives it, or is
/// about to be.
pub(super) fn is_displaced(world: &World, entity: Entity) -> bool {
    #[cfg(feature = "sculpting")]
    if sculpted(world, entity).is_some() {
        return true;
    }
    world.get::<Displaced>(entity).is_some()
}

/// The surface being sculpted, if painted height moves it, with what does so.
#[cfg(feature = "sculpting")]
fn sculpted(
    world: &World,
    entity: Entity,
) -> Option<(&sculpting::ChunkedMesh, &(Arc<HeightMap>, f32))> {
    let state = world.get_resource::<crate::SculptState>()?;
    let active = state.active && state.target_entity == Some(entity);
    let data = world.get_resource::<crate::sculpt_mode::SculptingData>()?;
    Some((
        data.chunked_mesh.as_ref().filter(|_| active)?,
        data.height.moving()?,
    ))
}

impl Shape {
    /// What is shown of an object in place of its geometry, if anything is.
    pub fn of(
        world: &World,
        entity: Entity,
        name: &str,
        material: &StandardMaterial,
    ) -> Result<Option<Self>, String> {
        let painted = world.get::<PaintedRelief>(entity);
        let own = || OwnRelief::of(painted, material, world.resource::<Assets<Image>>());
        #[cfg(feature = "sculpting")]
        if let Some((mesh, (map, amount))) = sculpted(world, entity) {
            return Ok(Some(Self {
                source: Source::Sculpted(mesh.clone(), map.clone(), *amount),
                size: map.size(),
                heights: map.times(*amount),
                own: own(),
            }));
        }
        let Some(displaced) = world.get::<Displaced>(entity) else {
            return Ok(None);
        };
        let shown = displaced.surface().filter(|_| !displaced.is_making());
        let (surface, _) = shown.ok_or_else(|| {
            format!(
                "The displayed shape of {name} is not finished yet. Try again in a moment, or \
                 export its own geometry."
            )
        })?;
        let mesh = world.get::<Mesh3d>(entity);
        let mesh = mesh.and_then(|mesh| world.resource::<Assets<Mesh>>().get(&mesh.0));
        let rest = mesh
            .and_then(vertices)
            .ok_or("An object is still loading.")?;
        let (relief, map, amount) = displaced.moved_by();
        Ok(Some(Self {
            source: Source::Shown(Rest {
                surface: surface.clone(),
                relief: relief.clone(),
                normals: rest.normals.to_vec(),
                tangents: rest.tangents.to_vec(),
            }),
            size: map.size(),
            heights: map.times(amount),
            own: own(),
        }))
    }

    /// Memory that making it needs from now on, with the file.
    pub fn bytes(&self) -> u64 {
        let texels = u64::from(self.size.0) * u64::from(self.size.1);
        let geometry = match &self.source {
            Source::Shown(rest) => rest.surface.whole_bytes(),
            #[cfg(feature = "sculpting")]
            Source::Sculpted(mesh, ..) => mesh.total_face_count() as u64 * PER_FACE,
        };
        geometry + texels * PER_TEXEL
    }

    /// One mesh of it, and the normal map for that.
    pub fn make(self) -> Result<(Whole, Picture), String> {
        let started = Instant::now();
        let size = self.size;
        let Rest {
            surface,
            relief,
            normals,
            tangents,
        } = match self.source {
            Source::Shown(rest) => rest,
            #[cfg(feature = "sculpting")]
            Source::Sculpted(mesh, map, amount) => rest(mesh, &map, amount)
                .ok_or("The sculpted surface has no texture coordinates to displace it by.")?,
        };
        let whole = surface.whole();
        let rest = painting::relief::Vertices {
            normals: &normals,
            tangents: &tangents,
        };
        if relief.atlas().dimensions() != size || !relief.fits(&rest) {
            return Err("The painted height of an object no longer fits it. Try again.".into());
        }
        let (width, height) = size;
        let mut rgba = vec![255; width as usize * height as usize * 4];
        let band = width as usize * 4 * BAND;
        rgba.par_chunks_mut(band).enumerate().for_each(|(i, out)| {
            let y = (i * BAND) as u32;
            let region = (0, y, width, (BAND as u32).min(height - y));
            let shown = self
                .own
                .displaced_normals(&relief, &rest, &self.heights, region);
            let left = whole.remaining(&surface, &relief, region, &shown);
            for (texel, normal) in out.as_chunks_mut::<4>().0.iter_mut().zip(left) {
                let part = |v: f32| ((v * 0.5 + 0.5) * 255.0).round() as u8;
                *texel = [part(normal.x), part(normal.y), part(normal.z), 255];
            }
        });
        info!(
            "Displayed shape for export: faces={}, vertices={}, elapsed_ms={}",
            surface.face_count(),
            whole.positions.len(),
            started.elapsed().as_millis()
        );
        let picture = Picture {
            half: false,
            width,
            height,
            rgba,
            srgb: false,
            repeats: false,
        };
        Ok((whole, picture))
    }
}

/// Pieces of a sculpted surface, moved as its chunks are on screen.
#[cfg(feature = "sculpting")]
fn rest(mesh: sculpting::ChunkedMesh, map: &HeightMap, amount: f32) -> Option<Rest> {
    let mut asset = mesh.to_bevy_mesh();
    drop(mesh);
    let tangents = crate::painted_relief::new_tangents(&asset)?;
    asset.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
    let below = crate::surface_cache::build(&asset)?;
    let vertices_of = crate::painted_height::vertices(&asset, &below)?;
    let surface = ShownSurface::new(&below, vertices_of, 0, map, amount);
    let (width, height) = map.size();
    let atlas = painting::SurfaceAtlas::new(below, width, height)?;
    let rest = vertices(&asset)?;
    Some(Rest {
        surface: Arc::new(surface),
        relief: Arc::new(Relief::new(Arc::new(atlas))),
        normals: rest.normals.to_vec(),
        tangents: rest.tangents.to_vec(),
    })
}
