//! Keeps layers that fill themselves up to date.
//!
//! A layer depends on its documents, the shape and size of the object, and
//! sometimes on where the object stands, the sun, the painted mask or the layers
//! below. [`Key`] names all of that. Whenever it differs from what the layer shows,
//! the layer is worked out again on another thread, one at a time. A mask being
//! painted is the exception: the few texels under the brush are followed at once.

use bevy::ecs::change_detection::Tick;
use bevy::prelude::*;
use painting::live_layer::{LiveLayer, LivePlanes};
use painting::procedural::{
    Painted, Placement, Program, Region, SurfaceInputs, built_in_materials,
};
use painting::uv_layers::{
    UvLayerDocument, UvLayerOp, UvLayers, UvLayersDocument, UvPaintTarget, uv_mask_coverage,
};
use painting::{SurfaceAtlas, SurfaceMesh};
use pentimento_ipc::{BevyToUi, LiveLayerCommand, LiveLayerState};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::lighting::SunLight;
use crate::live_pictures::LivePictures;
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::MeshPaintingResource;
use crate::surface_cache::SurfaceCache;

/// Objects whose measurements are kept. Each can take some hundred megabytes.
const KEPT_OBJECTS: usize = 2;
/// Seconds that meshes have to keep still, so that no sculpting stroke waits for
/// materials. Where something always moves, they are looked at now and then anyway.
const STILL: f32 = 0.25;
const PATIENCE: f32 = 5.0;
/// Time that one frame gives to what lies under the brush. The rest follows in the
/// next frames.
const FOLLOWING: Duration = Duration::from_millis(12);

/// Everything that the look of a live layer follows from.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    /// Without the places of nodes, which change nothing.
    live: Arc<LiveLayer>,
    /// The set of layers, which is replaced when a texture is resized.
    loaded: u64,
    size: (u32, u32),
    /// Contents of the mesh.
    shape: u64,
    /// Lengths of the object's axes.
    scale: [f32; 3],
    /// Present as far as the program looks at them.
    place: Option<(Mat3, Vec3)>,
    sun: Option<Vec3>,
    mask: Option<u64>,
    below: Option<Vec<(u32, u64)>>,
}

impl Key {
    /// Whether nothing differs but rounding, which turning an object leaves in its
    /// scale.
    fn matches(&self, other: &Self) -> bool {
        let near = |a: f32, b: f32| (a - b).abs() <= a.abs().max(b.abs()) * 1.0e-4;
        let same_scale = self.scale.iter().zip(other.scale).all(|(a, b)| near(*a, b));
        same_scale
            && *self
                == Self {
                    scale: self.scale,
                    ..other.clone()
                }
    }
}

struct Layer {
    live: LiveLayer,
    program: Arc<Program>,
    /// What it depends on now, and what was worked out last.
    now: Option<Key>,
    shown: Option<Key>,
    /// What could not be worked out, so that it is not tried over and over.
    failed: Option<Key>,
}

impl Layer {
    fn is_working(&self) -> bool {
        self.now.as_ref().is_none_or(|now| {
            let mut settled = self.shown.iter().chain(&self.failed);
            !settled.any(|known| now.matches(known))
        })
    }
}

/// A mask that is being painted, with everything that depends on it following.
struct Followed {
    layer: u32,
    mask: Vec<f32>,
    /// Rectangles that still show an earlier mask.
    late: VecDeque<Region>,
}

#[derive(Default)]
struct Object {
    /// The surface and everything learned about it, while it is kept.
    surface: Option<(u64, SurfaceInputs)>,
    used: u64,
    /// The set of layers that was looked at last, and the contents of the mesh.
    loaded: u64,
    shape: Option<u64>,
    layers: HashMap<u32, Layer>,
    followed: Option<Followed>,
}

/// Where a worker gets the surface from.
enum Source {
    Known(SurfaceInputs),
    Atlas(Arc<SurfaceAtlas>),
    /// Building the surface of a large mesh takes too long for the main thread.
    Mesh(Box<Mesh>),
}

struct Made {
    /// Absent for a mesh that cannot carry paint.
    inputs: Option<SurfaceInputs>,
    built: Option<(Arc<SurfaceMesh>, Arc<SurfaceAtlas>)>,
    planes: Option<LivePlanes>,
}

struct Job {
    object: u32,
    layer: u32,
    mesh: AssetId<Mesh>,
    key: Key,
    stop: Arc<AtomicBool>,
    result: Mutex<Receiver<Made>>,
    /// Finished, but not to be shown during a stroke.
    made: Option<Made>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Resource, Default)]
pub(crate) struct LiveLayers {
    objects: HashMap<u32, Object>,
    job: Option<Job>,
    uses: u64,
    /// The last change of any mesh, and when it was noticed.
    meshes: Option<(Tick, f32)>,
    /// The change up to which shapes are known, and when they were looked at.
    compared: Option<(Tick, f32)>,
    /// The last change an interface made: object, layer and its number.
    edit: Option<(u32, u32, u32)>,
    /// What interfaces were told last.
    told: Option<Option<Told>>,
}

type Told = (u32, u32, LiveLayer, u32, bool);

/// How an object stands in the scene, as far as patterns care.
struct Stance {
    mesh: AssetId<Mesh>,
    placement: Placement,
    /// The mesh asset is still the one from before sculpting, whose texture layout
    /// may have been replaced. Layers wait for the end of the session.
    sculpted: bool,
}

impl LiveLayers {
    /// Tell interfaces everything again.
    pub(crate) fn repeat(&mut self) {
        self.told = None;
    }
    /// Whether no mesh changed since shapes were looked at.
    fn knows_shapes(&self, tick: Tick) -> bool {
        self.compared.is_some_and(|(known, _)| known == tick)
    }
    /// Whether an object does not show a live layer as it is set now.
    fn is_working(&self, object: u32, layer: u32) -> bool {
        let object = self.objects.get(&object);
        // One that was not looked at yet is certainly not shown.
        object
            .and_then(|o| o.layers.get(&layer))
            .is_none_or(Layer::is_working)
    }

    /// Whether an object shows a layer as its document is now, even if that changed
    /// since the last look.
    fn shows(&self, object: u32, layer: &UvLayerDocument) -> bool {
        let id = layer.meta.id;
        let object = self.objects.get(&object);
        let known = object.and_then(|o| o.layers.get(&id));
        known.is_some_and(|k| Some(&k.live) == layer.live.as_ref() && !k.is_working())
    }

    /// Follow what the documents, the scene and the user's hand did.
    fn look(
        &mut self,
        painting: &MeshPaintingResource,
        stances: &HashMap<u32, Stance>,
        sun: Vec3,
        shape_of: Option<&mut dyn FnMut(AssetId<Mesh>) -> Option<u64>>,
    ) {
        self.objects.retain(|id, _| {
            let layers = painting.uv_layers(*id);
            stances.contains_key(id) && layers.is_some_and(has_live)
        });
        let mut shape_of = shape_of;
        for (id, stance) in stances {
            let Some(layers) = painting.uv_layers(*id).filter(|l| has_live(l)) else {
                continue;
            };
            let object = self.objects.entry(*id).or_default();
            if let Some(shape_of) = shape_of.as_mut() {
                object.shape = shape_of(stance.mesh);
            }
            object.look(layers, stance, sun);
        }
    }

    /// Lay the finished job into its layer, unless a stroke is in the way.
    fn receive(&mut self, painting: &mut MeshPaintingResource, cache: &mut SurfaceCache) {
        let Some(job) = &mut self.job else {
            return;
        };
        if job.made.is_none() {
            let received = job
                .result
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .try_recv();
            match received {
                Ok(made) => job.made = Some(made),
                Err(TryRecvError::Empty) => {
                    // What is set now may look quite different, but a drag should
                    // show steps on its way. Only a lost layer ends the work.
                    let wanted = self.objects.get(&job.object).is_some_and(|o| {
                        let now = o.layers.get(&job.layer).and_then(|l| l.now.as_ref());
                        now.is_some_and(|k| k.loaded == job.key.loaded && k.shape == job.key.shape)
                    });
                    if !wanted {
                        self.job = None;
                    }
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    warn!("A live layer could not be worked out");
                    job.made = Some(Made {
                        inputs: None,
                        built: None,
                        planes: None,
                    });
                }
            }
        }
        if painting.is_busy_with(job.object, job.layer) {
            return;
        }
        let mut job = self.job.take().expect("checked above");
        let made = job.made.take().expect("checked above");
        if let Some((surface, atlas)) = made.built {
            cache.adopt(job.mesh, job.key.shape, surface, atlas);
        }
        let Some(object) = self.objects.get_mut(&job.object) else {
            return;
        };
        if let Some(inputs) = made.inputs {
            self.uses += 1;
            object.used = self.uses;
            object.surface = Some((job.key.shape, inputs));
        }
        let Some(layer) = object.layers.get_mut(&job.layer) else {
            return;
        };
        let now = layer.now.as_ref();
        let fits = now.is_some_and(|k| {
            // An old mask must not come back under the brush for a moment.
            k.loaded == job.key.loaded && k.size == job.key.size && k.mask == job.key.mask
        });
        let laid = match made.planes {
            Some(planes) => fits && painting.lay_live(job.object, job.layer, planes),
            None => {
                layer.failed = Some(job.key.clone());
                false
            }
        };
        if laid {
            layer.shown = Some(job.key.clone());
        }
        self.forget_oldest();
    }

    fn forget_oldest(&mut self) {
        let mut kept: Vec<_> = self
            .objects
            .values_mut()
            .filter(|o| o.surface.is_some())
            .collect();
        kept.sort_by_key(|o| std::cmp::Reverse(o.used));
        for object in kept.into_iter().skip(KEPT_OBJECTS) {
            object.surface = None;
        }
    }

    /// The next layer to work out: from the bottom up, first those of `first`.
    fn next(
        &self,
        painting: &MeshPaintingResource,
        stances: &HashMap<u32, Stance>,
        first: Option<u32>,
    ) -> Option<(u32, u32)> {
        let ready = |id: &u32| stances.get(id).is_some_and(|stance| !stance.sculpted);
        let mut objects: Vec<u32> = self.objects.keys().copied().filter(ready).collect();
        objects.sort_by_key(|id| (Some(*id) != first, *id));
        objects.into_iter().find_map(|id| {
            let object = &self.objects[&id];
            if object.shape.is_none() || object.followed.is_some() {
                return None;
            }
            let layers = &painting.uv_layers(id)?.document().layers;
            let late = layers
                .iter()
                .find(|l| object.layers.contains_key(&l.meta.id) && self.is_working(id, l.meta.id));
            late.map(|l| (id, l.meta.id))
        })
    }

    fn start(
        &mut self,
        (id, layer_id): (u32, u32),
        painting: &MeshPaintingResource,
        stance: &Stance,
        cache: &mut SurfaceCache,
        meshes: &impl crate::surface_cache::MeshAssets,
    ) {
        let (Some(object), Some(layers)) = (self.objects.get(&id), painting.uv_layers(id)) else {
            return;
        };
        let layer = &object.layers[&layer_id];
        let key = layer.now.clone().expect("looked at before");
        let known = object.surface.as_ref().filter(|(shape, inputs)| {
            *shape == key.shape && inputs.texels().dimensions() == key.size
        });
        let source = match known {
            Some((_, inputs)) => Source::Known(inputs.clone()),
            None => match cache.known_atlas(meshes, stance.mesh, key.size) {
                Some(atlas) => Source::Atlas(atlas),
                None => match meshes.get(stance.mesh) {
                    // Others need the surface, too, so it is made once for all.
                    Some(mesh) if crate::surface_cache::is_large(mesh) => {
                        match cache.atlas_soon(meshes, stance.mesh, key.size) {
                            Some(atlas) => Source::Atlas(atlas),
                            None if cache.is_making(stance.mesh) => return,
                            None => Source::Mesh(Box::new(mesh.clone())),
                        }
                    }
                    Some(mesh) => Source::Mesh(Box::new(mesh.clone())),
                    None => return,
                },
            },
        };
        let document = layers.document();
        let painted = document.layers.iter().find(|l| l.meta.id == layer_id);
        let mask = painted
            .filter(|_| layer.program.uses_painted_mask())
            .and_then(painted_mask)
            .cloned();
        let below = layer
            .program
            .uses_color_below()
            .then(|| document.composite_below(layer_id));
        let (live, program) = (layer.live.clone(), layer.program.clone());
        let (placement, size) = (stance.placement, key.size);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (sender, result) = std::sync::mpsc::channel();
        let work = move || {
            let mut made = Made {
                inputs: None,
                built: None,
                planes: None,
            };
            let inputs = match source {
                Source::Known(mut inputs) => {
                    inputs.place(placement);
                    Some(inputs)
                }
                Source::Atlas(atlas) => Some(SurfaceInputs::of_atlas(&atlas, placement)),
                Source::Mesh(mesh) => crate::surface_cache::build(&mesh).and_then(|surface| {
                    let atlas = SurfaceAtlas::new(surface.clone(), size.0, size.1)?;
                    let atlas = Arc::new(atlas);
                    let inputs = SurfaceInputs::of_atlas(&atlas, placement);
                    made.built = Some((surface, atlas));
                    Some(inputs)
                }),
            };
            if let Some(inputs) = &inputs {
                let painted = Painted {
                    mask: mask.as_deref(),
                    below: below.as_deref(),
                };
                let whole = (0, 0, size.0, size.1);
                made.planes =
                    LivePlanes::evaluate(&live, &program, inputs, painted, whole, &stopped);
            }
            made.inputs = inputs;
            // Nobody listens any more if the layer went away meanwhile.
            let _ = sender.send(made);
        };
        let spawned = std::thread::Builder::new()
            .name("live layer".into())
            .spawn(work);
        match spawned {
            Ok(_) => {
                self.job = Some(Job {
                    object: id,
                    layer: layer_id,
                    mesh: stance.mesh,
                    key,
                    stop,
                    result: Mutex::new(result),
                    made: None,
                });
            }
            Err(error) => {
                warn!("Cannot work out a live layer: {error}");
                let object = self.objects.get_mut(&id);
                if let Some(layer) = object.and_then(|o| o.layers.get_mut(&layer_id)) {
                    layer.failed = Some(key);
                }
            }
        }
    }

    /// Let a layer follow the brush that paints its mask.
    fn follow(&mut self, painting: &mut MeshPaintingResource) {
        for (id, object) in &mut self.objects {
            let stroking = painting.stroke_on(*id).is_some();
            let Some(layers) = painting.uv_layers(*id) else {
                continue;
            };
            let active = layers.active();
            let layer_id = active.meta.id;
            if stroking && object.followed.is_none() {
                let follows = active.meta.paint_target == UvPaintTarget::Mask
                    && object.surface.is_some()
                    && object.layers.get(&layer_id).is_some_and(|l| {
                        let current = l.now.as_ref().zip(l.shown.as_ref());
                        l.program.uses_painted_mask() && current.is_some_and(|(a, b)| a.matches(b))
                    });
                if let Some(mask) = active.mask.as_ref().filter(|_| follows) {
                    object.followed = Some(Followed {
                        layer: layer_id,
                        mask: mask.clone(),
                        late: VecDeque::new(),
                    });
                }
            }
            let Some(followed) = &mut object.followed else {
                continue;
            };
            let (layer, surface) = (object.layers.get_mut(&followed.layer), &object.surface);
            let (Some(layer), Some((_, inputs))) = (layer, surface) else {
                object.followed = None;
                continue;
            };
            let same = active.meta.id == followed.layer
                && active.mask.as_ref().map(Vec::len) == Some(followed.mask.len());
            if same {
                for region in painting.changed_regions(*id) {
                    if !followed.late.contains(&region) {
                        followed.late.push_back(region);
                    }
                }
            }
            let stop = AtomicBool::new(false);
            let mut finished = same;
            // Nothing below changes while this layer is painted on.
            let below = (same && !followed.late.is_empty() && layer.program.uses_color_below())
                .then(|| layers.document().composite_below(followed.layer));
            let started = Instant::now();
            while same && started.elapsed() < FOLLOWING {
                let Some(region) = followed.late.pop_front() else {
                    break;
                };
                let layers = painting.uv_layers(*id).expect("checked above");
                let mask = layers.active().mask.as_deref().expect("checked above");
                let work = painting.get_uv_surface(*id).filter(|_| stroking);
                let work = work.map(|s| s.atlas.surface().pixels());
                let width = layers.document().width;
                take_region(&mut followed.mask, width, region, |i| match work {
                    Some(work) => uv_mask_coverage(work[i]),
                    None => mask[i],
                });
                let painted = Painted {
                    mask: Some(&followed.mask),
                    below: below.as_deref(),
                };
                let (live, program) = (&layer.live, &layer.program);
                let planes = LivePlanes::evaluate(live, program, inputs, painted, region, &stop);
                finished &= planes.is_some_and(|p| painting.lay_live(*id, followed.layer, p));
            }
            if !stroking {
                // Without anything late, every texel was worked out from the mask as it
                // is now. Otherwise the layer is worked out as a whole.
                finished &= followed.late.is_empty();
                let layers = painting.uv_layers(*id).expect("checked above");
                let stamp = layers.stamps(followed.layer).mask;
                match layer.shown.as_mut().filter(|_| finished) {
                    Some(shown) if shown.mask.is_some() => shown.mask = Some(stamp),
                    _ => layer.shown = None,
                }
                object.followed = None;
            }
        }
    }

    /// The live part of the active layer, if it is not what interfaces know.
    fn news(
        &mut self,
        painting: &MeshPaintingResource,
        selected: Option<u32>,
    ) -> Option<Option<LiveLayerState>> {
        let now = selected.and_then(|id| {
            let layer = painting.uv_layers(id)?.active();
            let layer_id = layer.meta.id;
            let edit = self.edit.filter(|(o, l, _)| (*o, *l) == (id, layer_id));
            let live = layer.live.clone();
            // After the last mask is gone, its number still has to come back.
            if live.is_none() && edit.is_none() {
                return None;
            }
            let working = live.is_some() && self.is_working(id, layer_id);
            let edit = edit.map_or(0, |(_, _, edit)| edit);
            Some((id, layer_id, live.unwrap_or_default(), edit, working))
        });
        if self.told.as_ref() == Some(&now) {
            return None;
        }
        self.told = Some(now.clone());
        Some(now.map(|(mesh_id, layer_id, live, edit, working)| {
            let value = |v: Result<serde_json::Value, _>| v.unwrap_or_default();
            LiveLayerState {
                mesh_id,
                layer_id,
                graph: live.graph.as_ref().map(|g| value(serde_json::to_value(g))),
                masks: value(serde_json::to_value(&live.masks)),
                edit,
                working,
            }
        }))
    }
}

impl Object {
    fn look(&mut self, layers: &UvLayers, stance: &Stance, sun: Vec3) {
        self.loaded = layers.loaded();
        let document = layers.document();
        let live = |id: &u32| {
            let layer = document.layers.iter().find(|l| l.meta.id == *id);
            layer.is_some_and(|l| l.live.is_some())
        };
        self.layers.retain(|id, _| live(id));
        for (index, layer) in document.layers.iter().enumerate() {
            let Some(live) = &layer.live else {
                continue;
            };
            let id = layer.meta.id;
            let known = self.layers.get(&id).is_some_and(|l| l.live == *live);
            if !known {
                // Layers only take documents that compile.
                let Ok(program) = live.program() else {
                    continue;
                };
                let shown = self.layers.remove(&id).and_then(|l| l.shown);
                self.layers.insert(
                    id,
                    Layer {
                        live: live.clone(),
                        program: Arc::new(program),
                        now: None,
                        shown,
                        failed: None,
                    },
                );
            }
            let entry = self.layers.get_mut(&id).expect("just made sure of");
            if layer.live_mask.is_none() {
                entry.shown = None;
            }
            let program = &entry.program;
            let linear = stance.placement.linear;
            let place = (linear, stance.placement.origin);
            entry.now = self.shape.map(|shape| Key {
                live: match &entry.now {
                    Some(now) if known => now.live.clone(),
                    _ => Arc::new(live.without_places()),
                },
                loaded: layers.loaded(),
                size: (document.width, document.height),
                shape,
                scale: [linear.x_axis, linear.y_axis, linear.z_axis].map(Vec3::length),
                place: program.uses_place().then_some(place),
                sun: program.uses_sun().then_some(sun),
                mask: program.uses_painted_mask().then(|| layers.stamps(id).mask),
                below: program.uses_color_below().then(|| {
                    let below = document.layers[..index].iter();
                    below
                        .map(|l| (l.meta.id, layers.stamps(l.meta.id).look))
                        .collect()
                }),
            });
        }
    }
}

fn has_live(layers: &UvLayers) -> bool {
    layers.document().layers.iter().any(|l| l.live.is_some())
}

/// The hand-painted mask of a layer, if it is in use.
fn painted_mask(layer: &UvLayerDocument) -> Option<&Vec<f32>> {
    layer.mask.as_ref().filter(|_| layer.meta.mask_enabled)
}

fn take_region(mask: &mut [f32], width: u32, (x, y, w, h): Region, value: impl Fn(usize) -> f32) {
    for row in y..y + h {
        let start = (row * width + x) as usize;
        for (i, v) in (start..).zip(&mut mask[start..start + w as usize]) {
            *v = value(i);
        }
    }
}

/// Runs after strokes were applied and before anything is shown, so that every
/// texture sees paint and live layers of the same moment.
#[allow(clippy::too_many_arguments)]
pub(crate) fn update_live_layers(
    mut live: ResMut<LiveLayers>,
    mut pictures: ResMut<LivePictures>,
    mut painting: ResMut<MeshPaintingResource>,
    mut cache: ResMut<SurfaceCache>,
    meshes: Res<Assets<Mesh>>,
    time: Res<Time>,
    mode: Option<Res<crate::PaintMode>>,
    objects: Query<(Entity, &PaintableMesh, &Mesh3d, &GlobalTransform)>,
    suns: Query<&GlobalTransform, With<SunLight>>,
    #[cfg(feature = "sculpting")] sculpt: Option<Res<crate::sculpt_mode::SculptState>>,
    mut outbound: Option<ResMut<crate::OutboundUiMessages>>,
) {
    #[cfg(feature = "sculpting")]
    let sculpted = sculpt.and_then(|state| state.target_entity);
    #[cfg(not(feature = "sculpting"))]
    let sculpted: Option<Entity> = None;
    let live = &mut *live;
    let painting = painting.bypass_change_detection();
    let mut stances = HashMap::new();
    let mut selected = None;
    for (entity, paintable, mesh, transform) in &objects {
        let id = paintable.mesh_id;
        if mode.as_ref().and_then(|m| m.direct_target) == Some(entity) {
            selected = Some(id);
        }
        if painting.history_conflicted(id) || !painting.uv_layers(id).is_some_and(has_live) {
            continue;
        }
        let affine = transform.affine();
        let sun = suns.iter().next().map(|sun| *sun.back());
        let placement = Placement {
            linear: affine.matrix3.into(),
            origin: affine.translation.into(),
            object: id,
            sun: sun.unwrap_or(Placement::default().sun),
        };
        stances.insert(
            id,
            Stance {
                mesh: mesh.0.id(),
                placement,
                sculpted: sculpted == Some(entity),
            },
        );
    }
    let now = time.elapsed_secs();
    let tick = meshes.last_changed();
    if live.meshes.is_none_or(|(known, _)| known != tick) {
        live.meshes = Some((tick, now));
    }
    let since = live.meshes.map_or(0.0, |(_, since)| since);
    // New objects must not wait, nor those whose layers came with a new mesh.
    let unseen = stances.keys().any(|id| {
        let loaded = painting.uv_layers(*id).map(UvLayers::loaded);
        let known = live.objects.get(id);
        known.is_none_or(|o| o.shape.is_none() || Some(o.loaded) != loaded)
    });
    let waited = live.compared.is_none_or(|(_, at)| now - at >= PATIENCE);
    let compare = unseen || waited || now - since >= STILL;
    if compare {
        live.compared = Some((tick, now));
    }
    let sun = stances.values().next().map_or(Vec3::Y, |s| s.placement.sun);
    let mut shape_of = |mesh| cache.contents(&meshes, mesh);
    let shape_of: &mut dyn FnMut(AssetId<Mesh>) -> Option<u64> = &mut shape_of;
    live.look(painting, &stances, sun, compare.then_some(shape_of));
    live.follow(painting);
    live.receive(painting, &mut cache);
    // Work on a shape that is already another would show nonsense for a moment.
    if live.job.is_none()
        && live.knows_shapes(tick)
        && let Some(next) = live.next(painting, &stances, selected)
        && let Some(stance) = stances.get(&next.0)
    {
        live.start(next, painting, stance, &mut cache, &meshes);
    }
    if let Some(outbound) = outbound.as_mut() {
        if let Some(layer) = live.news(painting, selected) {
            outbound.send(BevyToUi::LiveLayerChanged { layer });
        }
        let layers = selected.and_then(|id| painting.uv_layers(id));
        pictures.update(layers.map(|l| l.document()), outbound);
    }
}

/// Refuse work that would freeze a live layer in a state that is not its last one.
pub(crate) fn settled(
    world: &World,
    object: u32,
    concerns: impl Fn(&UvLayersDocument, u32) -> bool,
) -> Result<(), String> {
    let painting = world.get_resource::<MeshPaintingResource>();
    let (Some(live), Some(layers)) = (
        world.get_resource::<LiveLayers>(),
        painting.and_then(|r| r.uv_layers(object)),
    ) else {
        return Ok(());
    };
    let document = layers.document();
    let meshes = world.get_resource_ref::<Assets<Mesh>>();
    let known = meshes.is_none_or(|m| live.knows_shapes(m.last_changed()));
    let late = document.layers.iter().find(|l| {
        let id = l.meta.id;
        l.live.is_some() && concerns(document, id) && !(known && live.shows(object, l))
    });
    match late {
        Some(layer) => Err(format!(
            "\u{201c}{}\u{201d} is still being worked out. Try again in a moment.",
            layer.meta.name
        )),
        None => Ok(()),
    }
}

/// What a command needs whether or not layers can be changed now. True if that was
/// all of it.
pub(crate) fn note_command(world: &mut World, command: &LiveLayerCommand) -> bool {
    match command {
        LiveLayerCommand::ShowGraph { layer_id, mask } => {
            if let Some(mut pictures) = world.get_resource_mut::<LivePictures>() {
                pictures.show(layer_id.map(|id| (id, *mask)));
            }
            true
        }
        LiveLayerCommand::ShowMaterials => {
            let catalog = crate::live_pictures::catalog();
            world.resource_scope(|world, mut pictures: Mut<LivePictures>| {
                if let Some(mut outbound) = world.get_resource_mut::<crate::OutboundUiMessages>() {
                    outbound.send(catalog);
                    pictures.send_gallery(&mut outbound);
                }
            });
            true
        }
        // The number comes back even if the change is refused, and with it the
        // state that an interface has to return to.
        LiveLayerCommand::SetGraph { layer_id, edit, .. }
        | LiveLayerCommand::SetMasks { layer_id, edit, .. } => {
            let object = crate::uv_layer_scene::selected(world);
            if let Some((_, object)) = object
                && let Some(mut live) = world.get_resource_mut::<LiveLayers>()
            {
                live.edit = Some((object, *layer_id, *edit));
            }
            false
        }
        _ => false,
    }
}

/// Change what fills a layer of an object.
pub(crate) fn edit_command(
    world: &mut World,
    object: u32,
    command: &LiveLayerCommand,
) -> Result<(), String> {
    match command {
        LiveLayerCommand::CreateMaterial { material } => {
            let mut all = built_in_materials().iter();
            let material = all.find(|m| m.key == material).ok_or("Unknown material")?;
            let live = LiveLayer {
                graph: Some(material.graph()),
                masks: Default::default(),
            };
            let op = UvLayerOp::CreateLive(material.label.into(), live);
            let mut painting = world.resource_mut::<MeshPaintingResource>();
            painting.edit_uv_layer(object, op).map(|_| ())
        }
        LiveLayerCommand::SetGraph {
            layer_id,
            graph,
            run,
            ..
        } => set(world, object, *layer_id, *run, |live| {
            live.graph = Some(read(graph)?);
            Ok(())
        }),
        LiveLayerCommand::SetMasks {
            layer_id,
            masks,
            run,
            ..
        } => set(world, object, *layer_id, *run, |live| {
            live.masks = read(masks)?;
            Ok(())
        }),
        LiveLayerCommand::Bake { layer_id } => {
            settled(world, object, |_, layer| layer == *layer_id)?;
            let mut painting = world.resource_mut::<MeshPaintingResource>();
            painting
                .edit_uv_layer(object, UvLayerOp::Bake(*layer_id))
                .map(|_| ())
        }
        LiveLayerCommand::ShowGraph { .. } | LiveLayerCommand::ShowMaterials => Ok(()),
    }
}

fn read<T: serde::de::DeserializeOwned>(value: &serde_json::Value) -> Result<T, String> {
    T::deserialize(value).map_err(|e| format!("This material cannot be read: {e}"))
}

fn set(
    world: &mut World,
    object: u32,
    layer: u32,
    run: u32,
    change: impl FnOnce(&mut LiveLayer) -> Result<(), String>,
) -> Result<(), String> {
    let mut painting = world.resource_mut::<MeshPaintingResource>();
    let layers = painting.uv_layers(object).ok_or("Enable UV layers first")?;
    let mut all = layers.document().layers.iter();
    let known = all.find(|l| l.meta.id == layer).ok_or("Unknown UV layer")?;
    let mut live = known.live.clone().unwrap_or_default();
    change(&mut live)?;
    painting
        .set_live_layer(object, layer, live, run.into())
        .map(|_| ())
}
