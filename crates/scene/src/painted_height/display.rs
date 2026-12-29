//! What the scene shows of an object that is displaced by its painted height.
//!
//! The object's own mesh is hidden and pieces of the displaced surface have entities
//! below it, so painting height uploads only the pieces under the brush. Transform and
//! visibility come from the object, and so does the material.

use super::PaintedHeight;
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{MeshPaintTexture, MeshPaintingResource, Region};
#[cfg(feature = "selection")]
use crate::outline::{EntityIdMaterial, IdBufferMirror};
use crate::painted_relief::PaintedRelief;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::picking::prelude::Pickable;
use bevy::prelude::*;
use painting::displacement::{Piece, Vertices, splits_for};
use painting::relief::Relief;
use painting::stroke_paint::StrokePaint;
use painting::uv_layers::UvLayersDocument;
use painting::{FaceSides, HeightMap, ShownHit, ShownSurface, SurfaceMesh, SurfacePoint};
use pentimento_ipc::{PaintedHeightSettings, PaintedHeightView};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, OnceLock};
use web_time::Instant;

/// Triangles up to which a surface is displaced at once, without another thread.
const QUICK: usize = 60_000;
/// Triangles for each texel that a coarse object gets while it is displaced, and the
/// most of them. The normal map shows whatever is finer.
const FINER: f32 = 0.5;
const MOST_FINER: usize = 2_000_000;

/// Shows a part of a displaced surface. Such entities are not scene objects.
#[derive(Component)]
pub(crate) struct HeightPiece;

struct Shown {
    surface: Arc<ShownSurface>,
    entities: Vec<(Entity, Handle<Mesh>)>,
    material: Handle<StandardMaterial>,
    /// The same surface for tools that need all of it at once.
    whole: OnceLock<Option<Arc<SurfaceMesh>>>,
}

/// A displaced surface with the meshes of its pieces, made away from the scene.
pub(crate) struct Made {
    surface: ShownSurface,
    meshes: Vec<Mesh>,
    splits: u32,
    map: Arc<HeightMap>,
    amount: f32,
}

impl Made {
    fn new(
        below: &SurfaceMesh,
        vertices: Vertices,
        splits: u32,
        map: Arc<HeightMap>,
        amount: f32,
    ) -> Self {
        let surface = ShownSurface::new(below, vertices, splits, &map, amount);
        let all: Vec<usize> = (0..surface.pieces().len()).collect();
        let meshes = piece_meshes(&surface, &all);
        Self {
            meshes: meshes.into_iter().map(|(_, mesh)| mesh).collect(),
            surface,
            splits,
            map,
            amount,
        }
    }

    /// The displaced surface of an object with this mesh, which has tangents.
    #[cfg(feature = "sculpting")]
    pub fn of(
        relief: &Relief,
        mesh: &Mesh,
        settings: &PaintedHeightSettings,
        map: Arc<HeightMap>,
    ) -> Option<Self> {
        let below = relief.atlas().mesh();
        let vertices = vertices(mesh, below)?;
        let splits = splits(relief, settings);
        Some(Self::new(below, vertices, splits, map, settings.amount))
    }
}

/// How often the triangles of an object are split while it is displaced.
fn splits(relief: &Relief, settings: &PaintedHeightSettings) -> u32 {
    let faces = relief.atlas().mesh().face_count();
    match settings.finer {
        true => splits_for(faces, relief.texels(), FINER, MOST_FINER),
        false => 0,
    }
}

/// Changes of the paint that work in progress does not know of.
#[derive(Default)]
struct Late {
    all: bool,
    regions: Vec<Region>,
}

/// An object whose shown surface is moved by its painted height.
#[derive(Component)]
pub(crate) struct Displaced {
    /// The geometry and texture layout it was made for.
    relief: Arc<Relief>,
    splits: u32,
    amount: f32,
    map: Arc<HeightMap>,
    shown: Option<Shown>,
    making: Option<Mutex<Receiver<Made>>>,
    /// Where heights changed since the work in progress began.
    late: Late,
    /// All heights changed, without a mark on any tile.
    repainted: bool,
    /// Layers of the object, which is hidden while its pieces are shown.
    layers: Option<RenderLayers>,
    /// Outline mirror of the object, and its counterparts for the pieces.
    outline: Option<(Entity, Vec<Entity>)>,
    /// Counts the changes of the shown surface, over all objects.
    revision: u64,
}

impl Displaced {
    /// Everything about a surface that was made for a layout elsewhere.
    #[cfg(feature = "sculpting")]
    fn with(relief: Arc<Relief>, layers: Option<RenderLayers>, made: &Made) -> Self {
        Self {
            relief,
            splits: made.splits,
            amount: made.amount,
            map: made.map.clone(),
            shown: None,
            making: None,
            late: Late::default(),
            repainted: false,
            layers,
            outline: None,
            revision: 0,
        }
    }
    /// Build the same surface synchronously for a detached render. No display
    /// meshes or child entities are needed to join it for export.
    #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
    pub(crate) fn for_output(
        relief: Arc<Relief>,
        mesh: &Mesh,
        material: Handle<StandardMaterial>,
        settings: PaintedHeightSettings,
        map: Arc<HeightMap>,
    ) -> Result<Self, String> {
        let below = relief.atlas().mesh();
        let splits = splits(&relief, &settings);
        let faces = super::Faces::triangles(below.face_count(), true).after(splits);
        sculpting::operations::room_for(faces).map_err(|e| e.to_string())?;
        let attrs = vertices(mesh, below)
            .ok_or("Cannot displace a mesh without normals and texture coordinates")?;
        let surface = ShownSurface::new(below, attrs, splits, &map, settings.amount);
        let shown = Shown {
            surface: Arc::new(surface),
            entities: Vec::new(),
            material,
            whole: OnceLock::new(),
        };
        Ok(Self {
            relief,
            splits,
            amount: settings.amount,
            map,
            shown: Some(shown),
            making: None,
            late: Late::default(),
            repainted: false,
            layers: None,
            outline: None,
            revision: 0,
        })
    }

    /// The heights that it shows, unless they are still to be read.
    #[cfg(feature = "sculpting")]
    pub fn map(&self) -> Option<&Arc<HeightMap>> {
        (self.splits != u32::MAX && !self.repainted).then_some(&self.map)
    }
    /// Follow heights that were exchanged as a whole, without a mark on any tile.
    pub fn repaint(&mut self) {
        self.repainted = true;
    }
    pub fn is_making(&self) -> bool {
        self.making.is_some()
    }
    /// Whether the pieces take the place of the object's own mesh.
    pub fn is_shown(&self) -> bool {
        self.shown.is_some()
    }
    pub fn face_count(&self) -> Option<usize> {
        self.shown.as_ref().map(|s| s.surface.face_count())
    }
    /// Layers in which the object is seen, though its own mesh is hidden.
    pub fn layers(&self) -> Option<&RenderLayers> {
        self.layers.as_ref()
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    /// The shown surface and the one below it.
    pub fn surface(&self) -> Option<(&Arc<ShownSurface>, &SurfaceMesh)> {
        let shown = self.shown.as_ref()?;
        Some((&shown.surface, self.relief.atlas().mesh()))
    }
    /// The geometry it was made for, and what moves that.
    pub fn moved_by(&self) -> (&Arc<Relief>, &HeightMap, f32) {
        (&self.relief, &self.map, self.amount)
    }
    /// The shown surface as an ordinary one.
    pub fn whole(&self) -> Option<Arc<SurfaceMesh>> {
        let shown = self.shown.as_ref()?;
        let make = || shown.surface.surface().map(Arc::new);
        shown.whole.get_or_init(make).clone()
    }

    fn touch(&mut self) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static LAST: AtomicU64 = AtomicU64::new(0);
        self.revision = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(shown) = &mut self.shown {
            shown.whole = OnceLock::new();
        }
    }

    /// Remove the pieces, for a mode that hides the object to show its geometry in its
    /// own way. Returns the layers in which the object is seen.
    pub fn give_way(&self, object: Entity, commands: &mut Commands) -> Option<RenderLayers> {
        self.despawn(commands);
        commands.entity(object).remove::<Displaced>();
        self.layers.clone()
    }

    /// Show the object's own mesh again.
    fn close(&self, object: Entity, commands: &mut Commands) {
        self.despawn(commands);
        let mut object = commands.entity(object);
        object.try_remove::<Displaced>();
        if self.shown.is_some() {
            match self.layers.clone() {
                Some(layers) => object.try_insert(layers),
                None => object.try_remove::<RenderLayers>(),
            };
        }
    }

    fn despawn(&self, commands: &mut Commands) {
        for (entity, _) in self.shown.iter().flat_map(|shown| &shown.entities) {
            commands.entity(*entity).try_despawn();
        }
        if let Some((mirror, outlines)) = &self.outline {
            for entity in outlines {
                commands.entity(*entity).try_despawn();
            }
            let mut mirror = commands.entity(*mirror);
            mirror.try_insert(RenderLayers::layer(1));
        }
    }
}

/// Where the point of an object that a tool works on is seen.
pub(crate) fn seen(world: &World, object: Entity, hit: &painting::MeshHit) -> Vec3 {
    let displaced = world.get::<Displaced>(object);
    let place = world.get::<GlobalTransform>(object);
    let (Some((shown, _)), Some(place)) = (displaced.and_then(|d| d.surface()), place) else {
        return hit.world_pos;
    };
    place.transform_point(shown.position(&SurfacePoint {
        face: hit.face_id,
        barycentric: hit.barycentric,
        position: hit.world_pos,
    }))
}

/// The same for a place on the surface of an object.
pub(crate) fn seen_above(world: &World, object: Entity, place: Vec3) -> Option<Vec3> {
    let transform = world.get::<GlobalTransform>(object)?;
    let (shown, surface) = world.get::<Displaced>(object)?.surface()?;
    let local = transform.affine().inverse().transform_point3(place);
    let point = surface.closest_point(local, Mat3::IDENTITY, f32::MAX)?;
    Some(transform.transform_point(shown.position(&point)))
}

/// Nearest place where a world ray meets a displaced object, as a hit on the surface
/// below it. `t` is the distance to what is seen.
pub(crate) fn raycast(
    shown: &ShownSurface,
    surface: &SurfaceMesh,
    transform: &GlobalTransform,
    ray: &Ray3d,
    sides: FaceSides,
) -> Option<ShownHit> {
    let affine = transform.affine();
    let determinant = affine.matrix3.determinant();
    if !determinant.is_finite() || determinant == 0.0 {
        return None;
    }
    let inverse = affine.inverse();
    let origin = inverse.transform_point3(ray.origin);
    let direction = inverse.transform_vector3(*ray.direction);
    shown.raycast(surface, origin, direction, f32::INFINITY, sides)
}

/// Attributes of a mesh with tangents, which painted relief has seen to.
pub(crate) fn vertices(mesh: &Mesh, surface: &SurfaceMesh) -> Option<Vertices> {
    let (
        Some(VertexAttributeValues::Float32x3(positions)),
        Some(VertexAttributeValues::Float32x3(normals)),
        Some(VertexAttributeValues::Float32x4(tangents)),
        Some(VertexAttributeValues::Float32x2(uvs)),
    ) = (
        mesh.attribute(Mesh::ATTRIBUTE_POSITION),
        mesh.attribute(Mesh::ATTRIBUTE_NORMAL),
        mesh.attribute(Mesh::ATTRIBUTE_TANGENT),
        mesh.attribute(Mesh::ATTRIBUTE_UV_0),
    )
    else {
        return None;
    };
    let vertices = Vertices::new(surface, positions, normals, tangents, uvs)?;
    let vertices = match mesh.attribute(Mesh::ATTRIBUTE_UV_1) {
        Some(VertexAttributeValues::Float32x2(uvs)) => vertices.with_uv1(uvs),
        _ => vertices,
    };
    Some(match mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
        Some(VertexAttributeValues::Float32x4(colors)) => vertices.with_colors(colors),
        _ => vertices,
    })
}

fn piece_mesh(piece: &Piece) -> Mesh {
    let points = |values: &[Vec3]| values.iter().map(|v| v.to_array()).collect::<Vec<_>>();
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, points(&piece.positions));
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, points(&piece.normals));
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, piece.tangents.clone());
    let uvs: Vec<_> = piece.uvs.iter().map(|uv| uv.to_array()).collect();
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    if !piece.uv1.is_empty() {
        mesh.insert_attribute(
            Mesh::ATTRIBUTE_UV_1,
            piece.uv1.iter().map(|uv| uv.to_array()).collect::<Vec<_>>(),
        );
    }
    if !piece.colors.is_empty() {
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, piece.colors.clone());
    }
    mesh.insert_indices(Indices::U16(piece.indices.clone()));
    mesh
}

/// Meshes of some pieces, with their numbers and in the same order.
fn piece_meshes(surface: &ShownSurface, which: &[usize]) -> Vec<(usize, Mesh)> {
    let mut meshes = crate::projection_mapping::in_parallel(which.len(), |i| {
        vec![(i, piece_mesh(&surface.pieces()[which[i]]))]
    });
    // They come in the order in which they were finished.
    meshes.sort_unstable_by_key(|(i, _)| *i);
    meshes.iter_mut().for_each(|(i, _)| *i = which[*i]);
    meshes
}

/// The paint of one object, as it is at the moment.
struct Paint<'a> {
    document: &'a UvLayersDocument,
    active: &'a [[f32; 4]],
    stroke: Option<&'a StrokePaint>,
}
impl Paint<'_> {
    fn heights(&self) -> HeightMap {
        HeightMap::of(self.document, Some(self.active), self.stroke)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct Editors<'w> {
    #[cfg(feature = "sculpting")]
    sculpt: Option<Res<'w, crate::SculptState>>,
    #[cfg(feature = "mesh_editing")]
    polygons: Option<Res<'w, crate::MeshEditState>>,
    marker: std::marker::PhantomData<&'w ()>,
}
impl Editors<'_> {
    /// Whether an object is being sculpted.
    pub fn sculpt(&self, entity: Entity) -> bool {
        #[cfg(feature = "sculpting")]
        if let Some(state) = &self.sculpt {
            return state.active && state.target_entity == Some(entity);
        }
        let _ = entity;
        false
    }
    /// Whether a mode shows the geometry of an object in its own way.
    fn have(&self, entity: Entity) -> bool {
        if self.sculpt(entity) {
            return true;
        }
        #[cfg(feature = "mesh_editing")]
        if let Some(state) = &self.polygons
            && state.target_entity == Some(entity)
        {
            return true;
        }
        let _ = entity;
        false
    }
}

type Object<'a> = (
    Entity,
    &'a PaintableMesh,
    &'a Mesh3d,
    &'a MeshMaterial3d<StandardMaterial>,
    Option<&'a MeshPaintTexture>,
    Option<&'a PaintedRelief>,
    Option<&'a PaintedHeight>,
    Option<&'a mut Displaced>,
    Option<&'a RenderLayers>,
);

/// Bring the pieces of displaced objects in line with their paint and settings. Runs
/// before the marks of painted tiles are cleared.
pub(crate) fn show_displaced(
    mut commands: Commands,
    painting: Res<MeshPaintingResource>,
    mut meshes: ResMut<Assets<Mesh>>,
    editors: Editors,
    mut objects: Query<Object>,
    #[cfg(feature = "selection")] mirrors: Query<Mirror>,
) {
    for (entity, paintable, mesh, material, texture, relief, height, displaced, layers) in
        &mut objects
    {
        if editors.have(entity) {
            // They removed the pieces when they hid the object.
            continue;
        }
        let id = paintable.mesh_id;
        let settings = height.copied().unwrap_or_default().0;
        let relief = relief.filter(|relief| relief.bound);
        let (Some(relief), Some(texture), Some(paint), Some(surface)) = (
            relief.filter(|_| settings.view == PaintedHeightView::Displaced),
            texture,
            painting.uv_layers(id),
            painting.get_uv_surface(id),
        ) else {
            if let Some(displaced) = displaced {
                displaced.close(entity, &mut commands);
            }
            continue;
        };
        let paint = Paint {
            document: paint.document(),
            active: surface.atlas.surface().pixels(),
            stroke: painting.stroke_on(id),
        };
        let below = relief.relief.atlas().mesh();
        let splits = splits(&relief.relief, &settings);
        let fits = |displaced: &Displaced| Arc::ptr_eq(&displaced.relief, &relief.relief);
        let mut displaced = match displaced {
            // Its geometry changed, so nothing of it can be shown any more.
            Some(displaced) if !fits(&displaced) => {
                displaced.close(entity, &mut commands);
                continue;
            }
            Some(displaced) => displaced,
            None => {
                // Another mode has hidden the object and is about to show it again.
                if layers == Some(&RenderLayers::none()) {
                    continue;
                }
                commands.entity(entity).insert(Displaced {
                    relief: relief.relief.clone(),
                    splits: u32::MAX,
                    amount: settings.amount,
                    map: Arc::new(HeightMap::new((1, 1), vec![0.0])),
                    shown: None,
                    making: None,
                    late: Late::default(),
                    repainted: false,
                    layers: layers.cloned(),
                    outline: None,
                    revision: 0,
                });
                continue;
            }
        };
        let displaced = &mut *displaced;
        let exchanged = std::mem::take(&mut displaced.repainted);
        let repainted = texture.needs_full_upload || exchanged;
        let all = repainted || displaced.amount != settings.amount;
        let changed: Vec<Region> = match all {
            true => Vec::new(),
            false => {
                let tiles = surface.atlas.dirty_tiles();
                tiles.map(|t| surface.atlas.get_tile_bounds(t)).collect()
            }
        };
        displaced.amount = settings.amount;
        let started = Instant::now();
        if displaced.splits != splits {
            let Some(vertices) = meshes.get(&mesh.0).and_then(|m| vertices(m, below)) else {
                continue;
            };
            displaced.splits = splits;
            displaced.map = Arc::new(paint.heights());
            displaced.late = Late::default();
            let (below, map) = (relief.relief.atlas().mesh().clone(), displaced.map.clone());
            let amount = settings.amount;
            if below.face_count() << (2 * splits) <= QUICK {
                let made = Made::new(&below, vertices, splits, map, amount);
                arrive(
                    displaced,
                    made,
                    entity,
                    material,
                    meshes.bypass_change_detection(),
                    &mut commands,
                );
            } else {
                let (sender, receiver) = channel();
                let work = move || {
                    let made = Made::new(&below, vertices, splits, map, amount);
                    info!(
                        "Displaced surface made: faces={}, elapsed_ms={}",
                        made.surface.face_count(),
                        started.elapsed().as_millis()
                    );
                    // Without a receiver nobody wants it any more.
                    let _ = sender.send(made);
                };
                let running = crate::background::start("displacement", work).is_ok();
                displaced.making = running.then(|| Mutex::new(receiver));
            }
        } else if all || !changed.is_empty() {
            let mut touched = Vec::new();
            if repainted {
                displaced.map = Arc::new(paint.heights());
            } else if !changed.is_empty() {
                let map = Arc::make_mut(&mut displaced.map);
                for region in &changed {
                    let (active, stroke) = (Some(paint.active), paint.stroke);
                    let heights = paint.document.height_region(active, stroke, *region);
                    map.update(&heights);
                }
            }
            if displaced.making.is_some() {
                displaced.late.all |= all;
                displaced.late.regions.extend(&changed);
            }
            if let Some(shown) = &mut displaced.shown {
                let surface = Arc::make_mut(&mut shown.surface);
                if all {
                    surface.update_all(&displaced.map, settings.amount);
                    touched.extend(0..surface.pieces().len());
                } else {
                    touched = surface.update(&changed, &displaced.map, settings.amount);
                }
                let meshes = meshes.bypass_change_detection();
                for (piece, mesh) in piece_meshes(surface, &touched) {
                    // The handle keeps the ID in use, so this cannot fail.
                    let _ = meshes.insert(shown.entities[piece].1.id(), mesh);
                }
            }
            if !touched.is_empty() {
                displaced.touch();
            }
        }
        if let Some(making) = &displaced.making {
            let received = making.lock().unwrap_or_else(|e| e.into_inner()).try_recv();
            match received {
                Err(TryRecvError::Empty) => {}
                received => {
                    displaced.making = None;
                    if let Ok(mut made) = received {
                        let late = std::mem::take(&mut displaced.late);
                        let (map, amount) = (&displaced.map, displaced.amount);
                        let touched = if late.all {
                            made.surface.update_all(map, amount);
                            (0..made.surface.pieces().len()).collect()
                        } else {
                            made.surface.update(&late.regions, map, amount)
                        };
                        for (piece, mesh) in piece_meshes(&made.surface, &touched) {
                            made.meshes[piece] = mesh;
                        }
                        arrive(
                            displaced,
                            made,
                            entity,
                            material,
                            meshes.bypass_change_detection(),
                            &mut commands,
                        );
                    } else {
                        warn!("The painted height of an object could not be displaced");
                    }
                }
            }
        }
        if let Some(shown) = &mut displaced.shown
            && shown.material != material.0
        {
            shown.material = material.0.clone();
            for (piece, _) in &shown.entities {
                commands.entity(*piece).insert(material.clone());
            }
        }
        #[cfg(feature = "selection")]
        outline(displaced, entity, &mirrors, &mut commands);
    }
}

/// Put pieces in the place of the object's own mesh, or of earlier pieces. No tool looks
/// for changes of the pieces, so callers do not mark the meshes as changed.
fn arrive(
    displaced: &mut Displaced,
    made: Made,
    object: Entity,
    material: &MeshMaterial3d<StandardMaterial>,
    meshes: &mut Assets<Mesh>,
    commands: &mut Commands,
) {
    displaced.despawn(commands);
    displaced.outline = None;
    let entities = made
        .meshes
        .into_iter()
        .map(|mesh| {
            let mesh = meshes.add(mesh);
            let mut piece = commands.spawn((
                HeightPiece,
                ChildOf(object),
                Mesh3d(mesh.clone()),
                material.clone(),
                Pickable::IGNORE,
            ));
            if let Some(layers) = &displaced.layers {
                piece.insert(layers.clone());
            }
            (piece.id(), mesh)
        })
        .collect();
    commands.entity(object).insert(RenderLayers::none());
    displaced.shown = Some(Shown {
        surface: Arc::new(made.surface),
        entities,
        material: material.0.clone(),
        whole: OnceLock::new(),
    });
    displaced.touch();
}

/// Show an object with a displaced surface that was made elsewhere, from now on.
#[cfg(feature = "sculpting")]
pub(crate) fn show_made(world: &mut World, object: Entity, relief: Arc<Relief>, made: Made) {
    let Some(material) = world
        .get::<MeshMaterial3d<StandardMaterial>>(object)
        .cloned()
    else {
        return;
    };
    let layers = world.get::<RenderLayers>(object).cloned();
    let mut displaced = Displaced::with(relief, layers, &made);
    world.resource_scope(|world, mut meshes: Mut<Assets<Mesh>>| {
        let meshes = meshes.bypass_change_detection();
        let mut commands = world.commands();
        arrive(
            &mut displaced,
            made,
            object,
            &material,
            meshes,
            &mut commands,
        );
        commands.entity(object).insert(displaced);
    });
    world.flush();
}

#[cfg(feature = "selection")]
type Mirror<'a> = (
    Entity,
    &'a IdBufferMirror,
    &'a MeshMaterial3d<EntityIdMaterial>,
);

/// Draw the outline of a selected object around its pieces.
#[cfg(feature = "selection")]
fn outline(
    displaced: &mut Displaced,
    object: Entity,
    mirrors: &Query<Mirror>,
    commands: &mut Commands,
) {
    let mirror = mirrors.iter().find(|(_, m, _)| m.source == object);
    let Some((mirror, _, material)) = mirror else {
        // Its counterparts below it disappeared together with the mirror.
        displaced.outline = None;
        return;
    };
    let known = displaced.outline.as_ref().map(|(known, _)| *known);
    let Some(shown) = displaced.shown.as_ref().filter(|_| known != Some(mirror)) else {
        return;
    };
    commands.entity(mirror).insert(RenderLayers::none());
    let entities = shown.entities.iter().map(|(_, mesh)| {
        let piece = commands.spawn((
            HeightPiece,
            ChildOf(mirror),
            Mesh3d(mesh.clone()),
            material.clone(),
            RenderLayers::layer(1),
            Pickable::IGNORE,
        ));
        piece.id()
    });
    displaced.outline = Some((mirror, entities.collect()));
}
