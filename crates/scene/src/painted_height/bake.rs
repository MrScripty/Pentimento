//! Turning painted height into real geometry.
//!
//! The work runs on a thread of its own while the object stays usable. In object and
//! paint mode the result becomes one step of the scene's history, and in sculpt mode
//! one of the sculpting history. Both hold geometry and paint together.

use super::{PaintedHeight, faces, settings};
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::MeshPaintingResource;
use crate::painted_relief::new_tangents;
use crate::sculpt_mode::SculptSurface;
use crate::surface_cache::fingerprint;
use bevy::ecs::entity_disabling::Disabled;
use bevy::prelude::*;
use painting::HeightMap;
use painting::uv_layers::{LayerHeight, Stamps};
use pentimento_ipc::{PaintedHeightSettings, PaintedHeightView};
use sculpting::operations::{bake_height, room_for};
use sculpting::{ChunkedMesh, Displacement};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use web_time::Instant;

const TITLE: &str = "Baking the painted height";
/// Triangles up to which the editor waits for the result.
const QUICK: usize = 20_000;

/// Painted height that is part of the geometry and must not show a second time.
/// Exchanging it brings back how it was before, and again how it is now.
pub(crate) struct PutAway {
    /// Of all layers that were visible. Empty if they keep it.
    heights: Vec<LayerHeight>,
    /// How the object shows its height, if that differs: hidden where layers keep it.
    view: Option<Option<PaintedHeight>>,
}

impl PutAway {
    /// Take the height off the layers of an object, or only hide it there.
    pub fn perform(world: &mut World, object: Entity, keep: bool) -> Result<Self, String> {
        let mut away = Self {
            heights: Vec::new(),
            view: None,
        };
        if keep {
            away.view = Some(Some(PaintedHeight(PaintedHeightSettings {
                view: PaintedHeightView::Hidden,
                ..settings(world, object)
            })));
            away.exchange(world, object)?;
        } else {
            let heights = &mut away.heights;
            change_height(world, object, |layers| {
                *heights = layers.take_height();
                Ok(())
            })?;
        }
        Ok(away)
    }

    pub fn exchange(&mut self, world: &mut World, object: Entity) -> Result<(), String> {
        if !self.heights.is_empty() {
            let heights = &mut self.heights;
            change_height(world, object, |layers| layers.exchange_height(heights))?;
        }
        if let Some(view) = &mut self.view
            && let Ok(mut object) = world.get_entity_mut(object)
        {
            let now = object.take::<PaintedHeight>();
            if let Some(before) = std::mem::replace(view, now) {
                object.insert(before);
            }
        }
        Ok(())
    }
}

fn change_height(
    world: &mut World,
    object: Entity,
    change: impl FnOnce(&mut painting::uv_layers::UvLayers) -> Result<(), String>,
) -> Result<(), String> {
    let id = world.get::<PaintableMesh>(object).map(|p| p.mesh_id);
    let id = id.ok_or("This object has no paint.")?;
    let mut painting = world.resource_mut::<MeshPaintingResource>();
    painting.change_height(id, change)
}

/// The geometry of an object, in the form that its tools work with.
struct Geometry {
    mesh: Handle<Mesh>,
    /// Contents of that asset.
    contents: u64,
    sculpt: Option<SculptSurface>,
    #[cfg(feature = "mesh_editing")]
    polygons: Option<crate::ModelPolygons>,
}

/// A step of the scene's history: the geometry and the height of the other side.
pub(crate) struct Baked {
    object: Entity,
    geometry: Geometry,
    /// Contents of the object's asset while this step can be undone or redone.
    now: u64,
    away: PutAway,
    bytes: usize,
}

impl Baked {
    pub fn object(&self) -> Entity {
        self.object
    }
    /// Memory that this step needs, roughly.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn exchange(&mut self, world: &mut World) -> Result<(), String> {
        let handle = world.get::<Mesh3d>(self.object).map(|mesh| mesh.0.clone());
        let meshes = world.resource::<Assets<Mesh>>();
        let asset = handle.as_ref().and_then(|handle| meshes.get(handle));
        if asset.map(fingerprint) != Some(self.now) {
            return Err(
                "Baking the painted height cannot be taken back or done again: the geometry \
                 of the object was edited since."
                    .into(),
            );
        }
        self.away.exchange(world, self.object)?;
        let before = std::mem::replace(&mut self.now, self.geometry.contents);
        self.geometry.exchange(world, self.object, before);
        Ok(())
    }
}

impl Geometry {
    /// Swap with what the object has. `contents` are those of its present asset.
    fn exchange(&mut self, world: &mut World, object: Entity, contents: u64) {
        let mut object = world.entity_mut(object);
        if let Some(mut mesh) = object.get_mut::<Mesh3d>() {
            std::mem::swap(&mut mesh.0, &mut self.mesh);
        }
        self.contents = contents;
        let sculpt = object.take::<SculptSurface>();
        if let Some(other) = std::mem::replace(&mut self.sculpt, sculpt) {
            object.insert(other);
        }
        #[cfg(feature = "mesh_editing")]
        {
            let polygons = object.take::<crate::ModelPolygons>();
            if let Some(other) = std::mem::replace(&mut self.polygons, polygons) {
                object.insert(other);
            }
        }
        // Bounds follow the asset again.
        object.remove::<bevy::camera::primitives::Aabb>();
    }
}

/// What the height is baked into.
pub(crate) enum Source {
    Sculpted(ChunkedMesh),
    #[cfg(feature = "mesh_editing")]
    Polygons(painting::poly_mesh::PolyMesh),
    Plain(Mesh),
}

pub(crate) struct Made {
    pub(crate) asset: Mesh,
    contents: u64,
    pub(crate) sculpt: Option<SculptSurface>,
    #[cfg(feature = "mesh_editing")]
    pub(crate) polygons: Option<crate::ModelPolygons>,
}

impl Source {
    /// The work itself. `tangents` says that the asset had some, which its material
    /// may need.
    pub(crate) fn bake(
        self,
        map: Arc<HeightMap>,
        amount: f32,
        splits: u32,
        tangents: bool,
    ) -> Result<Made, String> {
        // Validate the requested subdivision count even for a caller that did
        // not come through the editor's face estimate.
        let faces = match &self {
            Self::Sculpted(mesh) => super::Faces::triangles(
                mesh.total_face_count(),
                mesh.level() + 1 == mesh.level_count(),
            ),
            #[cfg(feature = "mesh_editing")]
            Self::Polygons(mesh) => super::Faces::polygons(mesh),
            Self::Plain(asset) => super::Faces::triangles(super::triangles(asset), true),
        };
        room_for(faces.after(splits)).map_err(|e| e.to_string())?;
        let displacement = Displacement::new(map.clone(), amount);
        let sculpted = |mesh: &ChunkedMesh| {
            bake_height(mesh, &displacement, splits).map_err(|e| e.to_string())
        };
        let mut made = match self {
            Self::Sculpted(mesh) => {
                let mesh = sculpted(&mesh)?;
                let asset = mesh.to_bevy_mesh();
                let sculpt = SculptSurface::new(mesh, &asset);
                Made {
                    sculpt: Some(sculpt),
                    ..Made::from(asset)
                }
            }
            #[cfg(feature = "mesh_editing")]
            Self::Polygons(mesh) => {
                use painting::displacement::displaced_polygons;
                let mesh = displaced_polygons(&mesh, splits, &map, amount);
                let mesh = mesh.map_err(|e| e.to_string())?;
                let mut asset = ChunkedMesh::default().to_bevy_mesh();
                let polygons = crate::ModelPolygons::show(mesh, &mut asset);
                Made {
                    polygons: Some(polygons),
                    ..Made::from(asset)
                }
            }
            // The sculpt representation has no secondary UV or color
            // channels. Keep them on the same split vertices as the preview.
            Self::Plain(asset)
                if asset.contains_attribute(Mesh::ATTRIBUTE_COLOR)
                    || asset.contains_attribute(Mesh::ATTRIBUTE_UV_1) =>
            {
                return bake_attributes(asset, &map, amount, splits);
            }
            Self::Plain(asset) => {
                let mesh = ChunkedMesh::from_bevy_mesh(&asset).map_err(|e| e.to_string())?;
                drop(asset);
                Made::from(sculpted(&mesh)?.to_bevy_mesh())
            }
        };
        if tangents && let Some(tangents) = new_tangents(&made.asset) {
            made.asset
                .insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
        }
        Ok(made)
    }
}

fn bake_attributes(
    mut asset: Mesh,
    map: &HeightMap,
    amount: f32,
    splits: u32,
) -> Result<Made, String> {
    let below = crate::surface_cache::build(&asset).ok_or("Missing painted mesh")?;
    if !asset.contains_attribute(Mesh::ATTRIBUTE_TANGENT) {
        let tangents = new_tangents(&asset).ok_or("Missing texture directions")?;
        asset.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
    }
    let vertices =
        super::vertices(&asset, &below).ok_or("The shape cannot carry this height map")?;
    let moved = painting::ShownSurface::new(&below, vertices, splits, map, amount);
    painting::memory::room_for(moved.whole_bytes()).map_err(|e| e.to_string())?;
    let whole = moved.whole();
    asset.insert_attribute(Mesh::ATTRIBUTE_POSITION, whole.positions);
    asset.insert_attribute(Mesh::ATTRIBUTE_NORMAL, whole.normals);
    asset.insert_attribute(Mesh::ATTRIBUTE_TANGENT, whole.tangents);
    asset.insert_attribute(Mesh::ATTRIBUTE_UV_0, whole.uvs);
    if !whole.uv1.is_empty() {
        asset.insert_attribute(Mesh::ATTRIBUTE_UV_1, whole.uv1);
    }
    if !whole.colors.is_empty() {
        asset.insert_attribute(Mesh::ATTRIBUTE_COLOR, whole.colors);
    }
    asset.insert_indices(bevy::mesh::Indices::U32(whole.indices));
    Ok(Made::from(asset))
}

impl From<Mesh> for Made {
    fn from(asset: Mesh) -> Self {
        Self {
            contents: fingerprint(&asset),
            asset,
            sculpt: None,
            #[cfg(feature = "mesh_editing")]
            polygons: None,
        }
    }
}

/// What the paint of an object looks like, to notice any change of it.
type Look = Vec<(u32, Stamps, bool, u32)>;

fn look(world: &World, object: Entity) -> Option<Look> {
    let id = world.get::<PaintableMesh>(object)?.mesh_id;
    let layers = world
        .get_resource::<MeshPaintingResource>()?
        .uv_layers(id)?;
    let layer = |meta: &painting::uv_layers::UvLayerMeta| {
        let opacity = meta.opacity.to_bits();
        (meta.id, layers.stamps(meta.id), meta.visible, opacity)
    };
    let all = layers.document().layers.iter();
    Some(all.map(|l| layer(&l.meta)).collect())
}

struct Running {
    object: Entity,
    /// Paint and geometry that the result belongs to.
    look: Option<Look>,
    contents: u64,
    keep: bool,
    started: Instant,
    result: Mutex<Receiver<Result<Made, String>>>,
    /// The result, while a live layer is not settled yet.
    made: Option<Result<Made, String>>,
}

#[derive(Resource, Default)]
pub(super) struct Baking(Option<Running>);

/// What is being baked into an object.
pub(super) fn busy(world: &World, object: Entity) -> Option<String> {
    if super::edited(world) == Some(object)
        && let Some(title) = crate::sculpt_mode::running(world)
    {
        return Some(title.into());
    }
    let running = world.get_resource::<Baking>()?.0.as_ref()?;
    (running.object == object).then(|| TITLE.into())
}

/// Turn the height that an object shows into geometry.
pub(super) fn start(
    world: &mut World,
    object: Entity,
    splits: u32,
    keep: bool,
) -> Result<(), String> {
    if world.get::<crate::animation::Animation>(object).is_some() {
        return Err(crate::animation::DETACH.into());
    }
    if world.resource::<Baking>().0.is_some() {
        return Err("Painted height is being baked already. Try again in a moment.".into());
    }
    let sculpting = crate::sculpt_mode::face_count(world, object).is_some();
    if !sculpting && super::edited(world) == Some(object) {
        return Err("Leave Edit mesh mode to bake the painted height.".into());
    }
    let id = world.get::<PaintableMesh>(object).map(|p| p.mesh_id);
    let painting = world.get_resource::<MeshPaintingResource>();
    let painting = painting.ok_or("Painting is not available.")?;
    let nothing = "Nothing is painted with height on this object.";
    let id = id.ok_or(nothing)?;
    if painting.has_active_stroke() || painting.has_projection_preview() {
        return Err("Finish the stroke or the projection first.".into());
    }
    if painting.history_conflicted(id) {
        return Err("The paint of this object no longer fits it. Reopen the project.".into());
    }
    let document = painting.uv_layers(id).ok_or(nothing)?.document();
    let map = HeightMap::of(document, None, None);
    let PaintedHeightSettings { view, amount, .. } = settings(world, object);
    if view == PaintedHeightView::Hidden {
        // After a bake that kept it, this would add the same height again.
        return Err("The painted height is hidden. Show it first, then bake it.".into());
    }
    if map.most() == 0.0 || amount == 0.0 {
        return Err(match amount == 0.0 {
            true => "The height is shown with an amount of zero. Choose another one first.".into(),
            false => nothing.into(),
        });
    }
    let faces = faces(world, object);
    if splits > 0 && faces.split_once.is_none() {
        return Err(
            "Show the highest level of detail first, or bake with the detail as it is.".into(),
        );
    }
    let wanted = faces.after(splits);
    room_for(wanted).map_err(|refused| refused.to_string())?;
    let map = Arc::new(map);
    if sculpting {
        let displacement = Displacement::new(map, amount);
        crate::sculpt_mode::bake_painted_height(world, displacement, splits, keep);
        return Ok(());
    }
    // A live layer that is still being worked out would lay its height later.
    crate::live_layers::settled(world, id, |_, _| true)?;
    let handle = world.get::<Mesh3d>(object).ok_or("The object is gone.")?;
    let asset = world.resource::<Assets<Mesh>>().get(&handle.0);
    let asset = asset.ok_or("The mesh of this object is not loaded.")?;
    let source = source(world, object, asset);
    let tangents = asset.contains_attribute(Mesh::ATTRIBUTE_TANGENT);
    let contents = fingerprint(asset);
    let (sender, result) = channel();
    let work = move || {
        // Without a receiver the project was closed.
        let _ = sender.send(source.bake(map, amount, splits, tangents));
    };
    let running = Running {
        object,
        look: look(world, object),
        contents,
        keep,
        started: Instant::now(),
        result: Mutex::new(result),
        made: None,
    };
    if wanted.is_some_and(|faces| faces <= QUICK) {
        work();
    } else {
        let spawned = crate::background::start("height bake", work);
        spawned.map_err(|e| format!("Cannot start baking: {e}"))?;
    }
    world.resource_mut::<Baking>().0 = Some(running);
    Ok(())
}

fn source(world: &World, object: Entity, asset: &Mesh) -> Source {
    let sculpted = world.get::<SculptSurface>(object);
    if let Some(mesh) = sculpted.and_then(|surface| surface.current(asset)) {
        return Source::Sculpted(mesh.clone());
    }
    #[cfg(feature = "mesh_editing")]
    if let Some(mesh) = world
        .get::<crate::ModelPolygons>(object)
        .and_then(|polygons| polygons.current(asset))
    {
        return Source::Polygons(mesh.clone());
    }
    Source::Plain(asset.clone())
}

/// Give an object its new geometry once that is ready.
pub(super) fn finish(world: &mut World) {
    let Some(mut running) = world.resource_mut::<Baking>().0.take() else {
        return;
    };
    if world.get_entity(running.object).is_err() {
        // Its project was closed.
        return;
    }
    if running.made.is_none() {
        let result = running.result.get_mut().unwrap_or_else(|e| e.into_inner());
        running.made = match result.try_recv() {
            Ok(made) => Some(made),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                Some(Err("The work stopped unexpectedly.".to_owned()))
            }
        };
    }
    let id = world.get::<PaintableMesh>(running.object);
    let settled =
        id.is_none_or(|p| crate::live_layers::settled(world, p.mesh_id, |_, _| true).is_ok());
    if running.made.is_none() || !settled {
        world.resource_mut::<Baking>().0 = Some(running);
        return;
    }
    let made = running.made.take().expect("checked above");
    let started = running.started;
    let done = made.and_then(|made| {
        let faces = made.asset.indices().map_or(0, |i| i.len() / 3);
        install(world, &running, made)?;
        info!(
            "{TITLE}: faces={faces}, elapsed_ms={}",
            started.elapsed().as_millis()
        );
        Ok(())
    });
    if let Err(message) = done {
        super::report(
            world,
            format!("The painted height could not be baked. {message}"),
        );
    }
}

fn install(world: &mut World, running: &Running, made: Made) -> Result<(), String> {
    let object = running.object;
    let handle = world.get::<Mesh3d>(object).map(|mesh| mesh.0.clone());
    let handle = handle.filter(|_| world.get::<Disabled>(object).is_none());
    let handle = handle.ok_or("The object is gone.")?;
    let asset = world.resource::<Assets<Mesh>>().get(&handle);
    let same = asset.map(fingerprint) == Some(running.contents)
        && look(world, object) == running.look
        && super::edited(world) != Some(object);
    if !same {
        return Err("The object was changed meanwhile. Bake it again.".into());
    }
    let away = PutAway::perform(world, object, running.keep)?;
    let asset = world.resource::<Assets<Mesh>>().get(&handle);
    // Positions, normals and texture coordinates, and as much again for the form that
    // the tools work with.
    let per_vertex = 64 + 24;
    let vertices = asset.map_or(0, |mesh| mesh.count_vertices());
    let heights = away.heights.iter().map(LayerHeight::bytes).sum::<usize>();
    let bytes = vertices * per_vertex + heights;
    let contents = made.contents;
    let mut geometry = Geometry {
        // Others may show the asset of before, so this one gets its own.
        mesh: world.resource_mut::<Assets<Mesh>>().add(made.asset),
        contents,
        sculpt: made.sculpt,
        #[cfg(feature = "mesh_editing")]
        polygons: made.polygons,
    };
    geometry.exchange(world, object, running.contents);
    let step = Baked {
        object,
        geometry,
        now: contents,
        away,
        bytes,
    };
    #[cfg(feature = "atmosphere")]
    {
        use crate::look::{Change, Subject, record};
        record(world, Subject::Once, Change::BakedHeight(Box::new(step)));
    }
    #[cfg(not(feature = "atmosphere"))]
    let _ = step;
    Ok(())
}
