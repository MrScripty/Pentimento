//! What painting keeps of an object, made anew for the surface that sculpting leaves.
//!
//! The first frame after sculpting would otherwise work out the texture layout, the
//! normal map of the painted height and the displaced surface, each of them long for a
//! large object. Here they are made before sculpting ends, exactly as those owners would
//! make them.

use super::SculptingData;
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{MeshPaintTexture, MeshPaintingResource};
use crate::painted_height::{Made, PaintedHeight, show_made};
use crate::painted_relief::{Look, Original, OwnRelief, PaintedRelief, WholeRelief, new_tangents};
use crate::surface_cache::{self, SurfaceCache};
use bevy::prelude::*;
use painting::relief::{Ground, Relief};
use painting::{HeightMap, SurfaceAtlas, SurfaceMesh};
use pentimento_ipc::{PaintedHeightSettings, PaintedHeightView};
use std::sync::Arc;

/// What is to be made for an object, read from the scene.
pub(super) struct Wanted {
    /// Of the texture.
    size: (u32, u32),
    height: Option<Height>,
}

/// Painted height that the object shows.
struct Height {
    map: Arc<HeightMap>,
    /// The layout, if it stays the same.
    relief: Option<Arc<Relief>>,
    /// The object gets a new mesh.
    is_changed: bool,
    /// The normal map stays as well.
    keeps_normals: bool,
    look: Look,
    own: OwnRelief,
    seen: Seen,
}

/// What the painted height was read from.
#[derive(Clone, PartialEq)]
struct Seen {
    size: (u32, u32),
    /// Number of the last change of the paint.
    repaints: u64,
    settings: PaintedHeightSettings,
    below: Original,
}

/// Everything about the paint that follows from the surface.
pub(super) struct Repaint {
    contents: u64,
    /// `None` if the surface stays the same.
    layout: Option<(Arc<SurfaceMesh>, Arc<SurfaceAtlas>)>,
    height: Option<Shown>,
}

struct Shown {
    relief: Arc<Relief>,
    /// For a mesh that stays and has none yet.
    tangents: Option<Vec<[f32; 4]>>,
    normals: Option<WholeRelief>,
    displaced: Option<Made>,
    seen: Seen,
    /// The paint is still the same.
    is_current: bool,
}

/// The material of an object, which may show painted height already.
fn material(world: &World, object: Entity) -> Option<&StandardMaterial> {
    let handle = world.get::<MeshMaterial3d<StandardMaterial>>(object)?;
    let materials = world.get_resource::<Assets<StandardMaterial>>()?;
    materials.get(&handle.0)
}

impl Seen {
    fn now(world: &World, object: Entity) -> Option<Self> {
        let id = world.get::<PaintableMesh>(object)?.mesh_id;
        let painting = world.get_resource::<MeshPaintingResource>()?;
        let settings = world.get::<PaintedHeight>(object).copied();
        let settings = settings.unwrap_or_default().0;
        let below = Original::below(world.get(object), material(world, object)?);
        let shows_height = settings.view != PaintedHeightView::Hidden
            && painting.uv_layers(id)?.document().has_height()
            && painting.stroke_on(id).is_none()
            && !painting.history_conflicted(id);
        shows_height.then(|| Self {
            size: painting
                .get_uv_surface(id)
                .map_or((0, 0), |s| s.dimensions()),
            repaints: world.resource::<SculptingData>().height.repaints(),
            settings,
            below,
        })
    }
}

/// Whether the paint of an object changed in this frame.
fn is_repainted(world: &World, object: Entity) -> bool {
    let texture = world.get::<MeshPaintTexture>(object);
    let id = world.get::<PaintableMesh>(object).map(|p| p.mesh_id);
    let painting = world.get_resource::<MeshPaintingResource>();
    let surface = id.and_then(|id| painting?.get_uv_surface(id));
    texture.is_some_and(|t| t.needs_full_upload) || surface.is_some_and(|s| s.has_dirty_tiles())
}

impl Height {
    fn read(world: &World, object: Entity, is_changed: bool) -> Option<Self> {
        let seen = Seen::now(world, object)?;
        let id = world.get::<PaintableMesh>(object)?.mesh_id;
        let painting = world.get_resource::<MeshPaintingResource>()?;
        let painted = world.get::<PaintedRelief>(object);
        // One that is not shown may be left from an earlier surface.
        let bound = painted.filter(|painted| painted.bound);
        let kept = bound.filter(|_| !is_changed);
        let relief = kept.map(|painted| painted.relief.clone());
        let known = relief.as_ref().map(|relief| relief.atlas().dimensions());
        if known.is_some_and(|size| size != seen.size) {
            return None;
        }
        let is_displaced = seen.settings.view == PaintedHeightView::Displaced;
        let look = (
            seen.settings.amount,
            match is_displaced {
                true => Ground::Displaced,
                false => Ground::Flat,
            },
        );
        let is_repainted = is_repainted(world, object);
        let keeps_normals = !is_repainted
            && kept.is_some_and(|painted| !painted.is_behind() && painted.look() == look);
        if keeps_normals && !is_displaced {
            return None;
        }
        let known = world.resource::<SculptingData>().height.map();
        let known = known.filter(|map| !is_repainted && map.size() == seen.size);
        let map = known.cloned().or_else(|| {
            let active = painting.get_uv_surface(id)?.atlas.surface().pixels();
            let document = painting.uv_layers(id)?.document();
            Some(Arc::new(HeightMap::of(document, Some(active), None)))
        })?;
        Some(Self {
            map,
            relief,
            is_changed,
            keeps_normals,
            look,
            own: OwnRelief::of(painted, material(world, object)?, world.get_resource()?),
            seen,
        })
    }

    fn make(self, mesh: &mut Mesh, atlas: Option<&Arc<SurfaceAtlas>>) -> Option<Shown> {
        let mut missing = None;
        if !mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT) {
            // The normal map needs them, and nothing that identifies the mesh does.
            let tangents = new_tangents(mesh)?;
            missing = (!self.is_changed).then(|| tangents.clone());
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
        }
        let relief = match self.relief {
            Some(relief) => relief,
            None => Arc::new(Relief::new(atlas?.clone())),
        };
        let (mesh, map, settings) = (&*mesh, &self.map, &self.seen.settings);
        let displace = || match self.look.1 {
            Ground::Displaced => Made::of(&relief, mesh, settings, map.clone()),
            Ground::Flat => None,
        };
        let shade = || match self.keeps_normals {
            true => None,
            false => WholeRelief::new(relief.clone(), mesh, map, self.look, &self.own),
        };
        let (displaced, normals) = rayon::join(displace, shade);
        // One without the other would not fit together.
        let displaced = displaced.filter(|_| self.keeps_normals || normals.is_some());
        Some(Shown {
            relief,
            tangents: missing,
            normals,
            displaced,
            seen: self.seen,
            is_current: true,
        })
    }
}

impl Wanted {
    pub fn read(world: &World, object: Entity, is_changed: bool) -> Option<Self> {
        let id = world.get::<PaintableMesh>(object)?.mesh_id;
        let painting = world.get_resource::<MeshPaintingResource>()?;
        let size = painting.get_uv_surface(id)?.dimensions();
        let height = Height::read(world, object, is_changed);
        (is_changed || height.is_some()).then_some(Self { size, height })
    }

    /// Work it out for `mesh`, which gets tangents if the paint needs them.
    pub fn make(self, mesh: &mut Mesh, contents: u64) -> Option<Repaint> {
        let keeps_layout = self.height.as_ref().is_some_and(|h| h.relief.is_some());
        let layout = match keeps_layout {
            true => None,
            false => {
                let surface = surface_cache::build(mesh)?;
                let atlas = SurfaceAtlas::new(surface.clone(), self.size.0, self.size.1)?;
                Some((surface, Arc::new(atlas)))
            }
        };
        let atlas = layout.as_ref().map(|(_, atlas)| atlas);
        let height = self.height.and_then(|height| height.make(mesh, atlas));
        Some(Repaint {
            contents,
            layout,
            height,
        })
    }
}

impl Repaint {
    /// Find out whether the paint is still as it was read. Called while sculpt mode is
    /// active, which knows of every change.
    pub fn compare(&mut self, world: &World, object: Entity) {
        if let Some(height) = &mut self.height {
            height.is_current = !is_repainted(world, object)
                && Seen::now(world, object).as_ref() == Some(&height.seen);
        }
    }

    /// Give it to an object that has the surface now.
    pub fn show(self, world: &mut World, object: Entity) {
        let Some(id) = world.get::<Mesh3d>(object).map(|mesh| mesh.0.id()) else {
            return;
        };
        if let Some((surface, atlas)) = self.layout
            && world.contains_resource::<SurfaceCache>()
        {
            world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
                let meshes = world.resource_ref::<Assets<Mesh>>();
                cache.replace(&meshes, id, self.contents, surface, atlas);
            });
        }
        let Some(height) = self.height else {
            return;
        };
        if !height.is_current {
            // The paint changed since. Its owner reads it again, with this layout.
            if let Some(mut painted) = world.get_mut::<PaintedRelief>(object) {
                painted.follow(height.relief);
            }
            return;
        }
        if let Some(tangents) = height.tangents
            && let Some(mut mesh) = world.resource_mut::<Assets<Mesh>>().get_mut(id)
            && !mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT)
        {
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
        }
        if let Some(normals) = height.normals {
            normals.show(world, object);
        }
        if let Some(displaced) = height.displaced {
            show_made(world, object, height.relief, displaced);
        }
    }
}
