//! Keeps layers that fill themselves up to date.
//!
//! A layer depends on its documents, the shape and size of the object, and
//! sometimes on where the object stands, the sun, the painted mask or the layers
//! below. [`Key`] names all of that. Whenever it differs from what the layer shows,
//! the layer is worked out again on another thread, one at a time. A mask being
//! painted is the exception: the few texels under the brush are followed at once.
//!
//! With a suitable graphics card, the first result comes from there and differs from
//! the processor's by less than can be seen. Once the settings rest, the processor
//! works the same layer out again and has the last word. Baking, merging and exporting
//! wait for that, so that they give the same on every machine.
//!
//! A project file holds how a layer is made and not what comes out of it, so saving
//! waits for nothing. After opening one, everything is worked out again: first what is
//! being painted, then what the view shows, then the rest.

use bevy::ecs::change_detection::Tick;
use bevy::prelude::*;
use painting::live_layer::{Kept, LiveLayer, LivePlanes};
use painting::plane::Plane;
use painting::procedural::{
    Filled, Has, Painted, Placement, Prints, Program, Region, SurfaceInputs, built_in_materials,
};
use painting::spare::Spare;
use painting::uv_layers::{
    UvLayerDocument, UvLayerOp, UvLayers, UvLayersDocument, UvPaintTarget, uv_mask_coverage,
};
use painting::{SurfaceAtlas, SurfaceMesh};
use pentimento_ipc::{BevyToUi, LiveLayerCommand, LiveLayerState};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use web_time::{Duration, Instant};

use crate::animation::Animation;
use crate::lighting::SunLight;
use crate::live_gpu::Card;
use crate::live_pictures::LivePictures;
use crate::live_show::{Backdrop, Changes, Drawing, Layers, Prepared, Shown};
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::MeshPaintingResource;
use crate::rest_shape::{self, RestShape};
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

/// How long settings have to rest before the processor confirms the card's result.
const REST: Duration = Duration::from_millis(400);
/// How long layers may stay empty before interfaces hear how many are left.
const PATIENT: Duration = Duration::from_millis(600);
/// Memory for the next result is given back after nothing was worked out for so long.
const IDLE: Duration = Duration::from_secs(120);

/// Everything that the look of a live layer follows from.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    /// Without the places of nodes, which change nothing.
    live: Arc<LiveLayer>,
    /// The set of layers, which is replaced when a texture is resized.
    loaded: u64,
    size: (u32, u32),
    /// Contents of the mesh as it is at rest.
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
    prints: Prints,
    /// What it depends on now, since when, and what was worked out last.
    now: Option<Key>,
    since: Instant,
    shown: Option<Key>,
    /// Each channel as it was worked out last.
    shown_prints: Option<Prints>,
    /// The channels that the processor worked out, whose numbers are final.
    exact: Kept,
    /// What could not be worked out, so that it is not tried over and over.
    failed: Option<Key>,
    /// The layer has no planes yet, not even those of earlier settings.
    empty: bool,
}

impl Layer {
    /// Whether the layer does not show its settings at all, not even roughly.
    fn is_late(&self) -> bool {
        self.now.as_ref().is_none_or(|now| {
            let mut settled = self.shown.iter().chain(&self.failed);
            !settled.any(|known| now.matches(known))
        })
    }
    /// Whether the settings as they are now cannot be worked out.
    fn has_failed(&self) -> bool {
        let failed = self.now.as_ref().zip(self.failed.as_ref());
        failed.is_some_and(|(now, failed)| now.matches(failed))
    }
    /// Whether the processor still has to confirm what the layer shows.
    fn is_rough(&self) -> bool {
        self.exact != Kept::ALL && !self.has_failed()
    }
    /// Whether a picture of the layer would be wrong. Planes that came with a file show
    /// it as it was saved.
    fn is_missing(&self) -> bool {
        self.is_late() && (self.empty || self.shown.is_some())
    }
    fn is_working(&self) -> bool {
        self.is_late() || self.is_rough()
    }
    /// The channels that the settings as they are now leave as they show.
    fn unchanged(&self) -> Kept {
        let (Some(now), Some(shown), Some(old)) = (&self.now, &self.shown, self.shown_prints)
        else {
            return Kept::default();
        };
        let same = now.matches(&Key {
            live: now.live.clone(),
            ..shown.clone()
        });
        let new = self.prints;
        Kept {
            color: same && new.color == old.color,
            material: same && (new.roughness, new.metallic) == (old.roughness, old.metallic),
            height: same && new.height == old.height,
            mask: same && new.mask == old.mask,
            shading: same && new.shading == old.shading,
        }
    }
}

fn both(a: Kept, b: Kept) -> Kept {
    Kept {
        color: a.color && b.color,
        material: a.material && b.material,
        height: a.height && b.height,
        mask: a.mask && b.mask,
        shading: a.shading && b.shading,
    }
}

/// A mask that is being painted, with everything that depends on it following.
struct Followed {
    layer: u32,
    mask: Vec<f32>,
    /// Rectangles that still show an earlier mask.
    late: VecDeque<Region>,
}

/// Contents of an object's mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    /// As it is seen, which relief follows.
    shown: u64,
    /// As it is at rest. Layers are worked out on that, so no pose changes them.
    rest: u64,
    /// The last change of the animation, if there is one.
    animated: Option<Tick>,
}

/// Finds the contents of a mesh, given those that were known before.
type ShapeOf<'a> = dyn FnMut(&Stance, Option<Shape>) -> Option<Shape> + 'a;

impl Shape {
    fn of(stance: &Stance, shown: u64, meshes: &Assets<Mesh>, known: Option<Self>) -> Self {
        let Some(animation) = &stance.animation else {
            return Self {
                shown,
                rest: shown,
                animated: None,
            };
        };
        let animated = Some(animation.last_changed());
        if let Some(known) = known.filter(|k| (k.shown, k.animated) == (shown, animated)) {
            return known;
        }
        let mesh = meshes.get(stance.mesh);
        Self {
            shown,
            rest: mesh.map_or(shown, |mesh| rest_shape::contents(animation, mesh)),
            animated,
        }
    }
}

#[derive(Default)]
struct Object {
    /// The surface and everything learned about it, while it is kept.
    surface: Option<(u64, SurfaceInputs)>,
    used: u64,
    /// The set of layers that was looked at last, and the contents of the mesh.
    loaded: u64,
    shape: Option<Shape>,
    /// Layers wait for the end of a sculpting session.
    sculpted: bool,
    layers: HashMap<u32, Layer>,
    followed: Option<Followed>,
    backdrop: Option<Arc<Backdrop>>,
}

/// Where a worker gets the surface from.
enum Source {
    Known(SurfaceInputs),
    Atlas(Arc<SurfaceAtlas>),
    /// Building the surface of a large mesh takes too long for the main thread.
    Mesh(Box<Mesh>),
    /// The object is posed, and nothing else needs the surface that it has at rest.
    Rest(Box<RestShape>),
}

struct Made {
    /// Absent for a mesh that cannot carry paint.
    inputs: Option<SurfaceInputs>,
    built: Option<(Arc<SurfaceMesh>, Arc<SurfaceAtlas>)>,
    planes: Option<LivePlanes>,
    /// Whether the processor made the planes.
    exact: bool,
    prepared: Option<Prepared>,
}

struct Job {
    object: u32,
    layer: u32,
    mesh: AssetId<Mesh>,
    /// Contents of that mesh as the object was seen then.
    shown: u64,
    key: Key,
    prints: Prints,
    /// Only confirms what shows already, so anything else goes first.
    confirms: bool,
    /// What the worker draws on, renewed as long as that is still right.
    layers: Option<Arc<Layers>>,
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
    /// When something was worked out last, and memory for the next time.
    worked: Option<Instant>,
    spare: Arc<Spare>,
    uses: u64,
    /// The last change of any mesh, and when it was noticed.
    meshes: Option<(Tick, f32)>,
    /// The change up to which shapes are known, and when they were looked at.
    compared: Option<(Tick, f32)>,
    /// The last change an interface made: object, layer and its number.
    edit: Option<(u32, u32, u32)>,
    /// What interfaces were told last.
    told: Option<Option<Told>>,
    progress: Progress,
}

/// How many layers that had no planes got them, for whoever waits for a project.
#[derive(Default)]
struct Progress {
    done: usize,
    left: usize,
    since: Option<Instant>,
    told: [usize; 2],
}

impl Progress {
    /// Take how many are left now. Gives how many of how many are done if interfaces
    /// have to hear it: not for a moment's work, and both 0 at the end.
    fn follow(&mut self, left: usize) -> Option<[usize; 2]> {
        self.done += self.left.saturating_sub(left);
        self.left = left;
        let since = *self.since.get_or_insert_with(Instant::now);
        let mut now = [self.done, self.done + left];
        if left == 0 {
            (self.done, self.since, now) = (0, None, [0; 2]);
        } else if since.elapsed() < PATIENT {
            return None;
        }
        (std::mem::replace(&mut self.told, now) != now).then_some(now)
    }
}

type Told = (u32, u32, LiveLayer, u32, bool);

/// What a stance is taken from.
type Standing = (
    Entity,
    &'static PaintableMesh,
    &'static Mesh3d,
    &'static GlobalTransform,
    Option<&'static ViewVisibility>,
    Option<Ref<'static, Animation>>,
);

/// How an object stands in the scene, as far as patterns care.
struct Stance<'a> {
    mesh: AssetId<Mesh>,
    animation: Option<Ref<'a, Animation>>,
    placement: Placement,
    /// The mesh asset is still the one from before sculpting, whose texture layout
    /// may have been replaced. Layers wait for the end of the session.
    sculpted: bool,
    /// Some view shows it.
    seen: bool,
}

impl Stance<'_> {
    /// What the shape at rest is made from, if the mesh shows a pose.
    fn rest_shape(&self, meshes: &Assets<Mesh>) -> Option<RestShape> {
        RestShape::of(self.animation.as_deref(), meshes.get(self.mesh)?)
    }
}

impl LiveLayers {
    /// Tell interfaces everything again.
    pub(crate) fn repeat(&mut self) {
        self.told = None;
        self.progress.told = [0; 2];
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
        shape_of: Option<&mut ShapeOf>,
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
                object.shape = shape_of(stance, object.shape);
            }
            object.look(layers, stance, sun);
        }
    }

    /// Lay the finished job into its layer, unless a stroke is in the way.
    fn receive(
        &mut self,
        painting: &mut MeshPaintingResource,
        cache: &mut SurfaceCache,
        textures: &mut Shown,
        tick: Tick,
    ) {
        let compared = self.knows_shapes(tick);
        let mut waiting = self.objects.values().flat_map(|o| o.layers.values());
        if self.job.as_ref().is_some_and(|job| job.confirms) && waiting.any(Layer::is_late) {
            self.job = None;
        }
        let Some(job) = &mut self.job else {
            return;
        };
        if let (Some(layers), Some(now)) = (&job.layers, painting.uv_layers(job.object)) {
            layers.renew(now, job.layer);
        }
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
                        exact: true,
                        prepared: None,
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
            cache.adopt(job.mesh, job.shown, surface, atlas);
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
        // A pose gives relief other normals than those that the textures were drawn for.
        let same_pose = object.shape.is_some_and(|shape| {
            shape.shown == job.shown && (compared || shape.animated.is_none())
        });
        let laid = match (made.planes, made.prepared) {
            (Some(planes), prepared) if fits => {
                let kept = planes.kept;
                let place = (job.object, job.layer);
                let shown = match prepared {
                    // Sculpting only learns of new heights from the marks of tiles.
                    Some(prepared) if !object.sculpted && same_pose => {
                        let shape = job.shown;
                        textures.exchange(painting, place, planes, prepared, shape, &self.spare)
                    }
                    _ => Err(planes),
                };
                shown
                    .unwrap_or_else(|planes| painting.lay_live(place.0, place.1, planes))
                    .then_some(kept)
            }
            (Some(planes), _) => {
                planes.recycle(&self.spare);
                None
            }
            (None, _) => {
                layer.failed = Some(job.key.clone());
                None
            }
        };
        if let Some(kept) = laid {
            layer.shown = Some(job.key.clone());
            layer.shown_prints = Some(job.prints);
            let exact = |kept: bool, before: bool| if kept { before } else { made.exact };
            layer.exact = Kept {
                color: exact(kept.color, layer.exact.color),
                material: exact(kept.material, layer.exact.material),
                height: exact(kept.height, layer.exact.height),
                mask: exact(kept.mask, layer.exact.mask),
                shading: exact(kept.shading, layer.exact.shading),
            };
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

    /// The next layer to work out, and whether that only confirms what it shows.
    fn next(
        &self,
        painting: &MeshPaintingResource,
        stances: &HashMap<u32, Stance>,
        first: Option<u32>,
    ) -> Option<((u32, u32), bool)> {
        let late = self.find(painting, stances, first, Layer::is_late);
        let rough = |l: &Layer| l.is_rough() && l.since.elapsed() >= REST;
        late.map(|found| (found, false))
            .or_else(|| Some((self.find(painting, stances, first, rough)?, true)))
    }

    /// The first layer that `wanted` is true for: from the bottom up, first those of
    /// `first`, then of what is seen.
    fn find(
        &self,
        painting: &MeshPaintingResource,
        stances: &HashMap<u32, Stance>,
        first: Option<u32>,
        wanted: impl Fn(&Layer) -> bool,
    ) -> Option<(u32, u32)> {
        let ready = |id: &u32| stances.get(id).is_some_and(|stance| !stance.sculpted);
        let mut objects: Vec<u32> = self.objects.keys().copied().filter(ready).collect();
        objects.sort_by_key(|id| (Some(*id) != first, !stances[id].seen, *id));
        objects.into_iter().find_map(|id| {
            let object = &self.objects[&id];
            if object.shape.is_none() || object.followed.is_some() {
                return None;
            }
            let layers = &painting.uv_layers(id)?.document().layers;
            let found = layers
                .iter()
                .find(|l| object.layers.get(&l.meta.id).is_some_and(&wanted));
            found.map(|l| (id, l.meta.id))
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        (id, layer_id): (u32, u32),
        confirms: bool,
        textures: &mut Shown,
        painting: &MeshPaintingResource,
        stance: &Stance,
        cache: &mut SurfaceCache,
        meshes: &impl crate::surface_cache::MeshAssets,
    ) {
        let (Some(object), Some(layers)) = (self.objects.get_mut(&id), painting.uv_layers(id))
        else {
            return;
        };
        let layer = &object.layers[&layer_id];
        let key = layer.now.clone().expect("looked at before");
        let shown = object.shape.expect("looked at before").shown;
        let known = object.surface.as_ref().filter(|(shape, inputs)| {
            *shape == key.shape && inputs.texels().dimensions() == key.size
        });
        let source = match known {
            Some((_, inputs)) => Source::Known(inputs.clone()),
            None if let Some(rest) = stance.rest_shape(meshes) => Source::Rest(Box::new(rest)),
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
        // A copy shares the numbers, and the thread opens them if they rest.
        let mask = painted
            .filter(|_| layer.program.uses_painted_mask())
            .and_then(painted_mask)
            .cloned();
        let below = layer
            .program
            .uses_color_below()
            .then(|| document.composite_below(layer_id));
        let card = textures.card().filter(|_| !confirms);
        // The processor also works out again what only the card did so far.
        let kept = match card {
            Some(_) => layer.unchanged(),
            None => both(layer.unchanged(), layer.exact),
        };
        let (live, prints) = (layer.live.clone(), layer.prints);
        let program = Arc::new(layer.program.only(Has {
            color: !kept.color,
            roughness: !kept.material,
            metallic: !kept.material,
            height: !kept.height,
            mask: !kept.mask,
            shading: !kept.shading,
        }));
        let (placement, size) = (stance.placement, key.size);
        let known = object.backdrop.as_ref();
        let mesh = meshes.get(stance.mesh);
        object.backdrop = textures.backdrop(id, shown, size, known, mesh);
        let lent = Arc::new(Layers::lend(layers, layer_id));
        let drawing = object.backdrop.clone().map(|backdrop| Drawing {
            layer: layer_id,
            layers: lent.clone(),
            backdrop,
            changes: Changes {
                color: !(kept.color && kept.mask),
                material: !(kept.material && kept.mask),
                relief: !(kept.height && kept.mask),
                shading: !(kept.shading && kept.mask),
            },
            device: textures.device.as_deref().cloned(),
        });
        let spare = self.spare.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (sender, result) = std::sync::mpsc::channel();
        let work = move || {
            if confirms {
                painting::threads::calmly();
            }
            let mut made = Made {
                inputs: None,
                built: None,
                planes: None,
                exact: true,
                prepared: None,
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
                Source::Rest(shape) => shape.mesh().ok().and_then(|mesh| {
                    let surface = crate::surface_cache::build(&mesh)?;
                    let atlas = SurfaceAtlas::new(surface, size.0, size.1)?;
                    Some(SurfaceInputs::of_atlas(&atlas, placement))
                }),
            };
            if let Some(inputs) = &inputs {
                let painted = Painted {
                    mask: mask.as_deref(),
                    below: below.as_deref(),
                };
                let work = Work {
                    live: &live,
                    program: &program,
                    inputs,
                    painted,
                    kept,
                    spare: &spare,
                    stop: &stopped,
                };
                // Room for the textures is made while the card is at work.
                std::thread::scope(|scope| {
                    let stages = drawing
                        .as_ref()
                        .filter(|_| !cfg!(target_arch = "wasm32") && card.is_some());
                    let stages = stages.map(|d| scope.spawn(|| d.stages()));
                    let quick = card.and_then(|card| work.on_card(&card));
                    made.exact = quick.is_none();
                    made.planes = quick.or_else(|| work.on_processor());
                    let stages = stages.map(|s| s.join().ok().flatten());
                    if let (Some(d), Some(planes)) = (&drawing, &made.planes) {
                        let stages = stages.unwrap_or_else(|| d.stages());
                        made.prepared =
                            stages.and_then(|s| d.draw(&live, planes, s, &spare, &stopped));
                    }
                });
            }
            made.inputs = inputs;
            // Nobody listens any more if the layer went away meanwhile.
            let _ = sender.send(made);
        };
        let spawned = crate::background::start("live layer", work);
        match spawned {
            Ok(_) => {
                self.job = Some(Job {
                    object: id,
                    layer: layer_id,
                    mesh: stance.mesh,
                    shown,
                    key,
                    prints,
                    confirms,
                    layers: Some(lent),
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

    /// Whether something is under way on an object or about to begin.
    pub(crate) fn is_busy(&self, id: u32) -> bool {
        let object = self.objects.get(&id);
        self.job.as_ref().is_some_and(|job| job.object == id)
            || object.is_some_and(|o| {
                let late = |l: &Layer| l.is_late() && !l.has_failed();
                o.followed.is_some() || !o.sculpted && o.layers.values().any(late)
            })
    }
    /// Forget what can be found again about an object that nobody works on.
    pub(crate) fn forget_look(&mut self, id: u32) {
        if let Some(object) = self.objects.get_mut(&id) {
            object.backdrop = None;
        }
    }

    /// Give back memory that was kept for the next result, if none comes.
    fn rest(&mut self, textures: &Shown) {
        if self.job.is_some() {
            self.worked = Some(Instant::now());
        } else if let Some(worked) = self.worked
            && (self.objects.is_empty() || worked.elapsed() > IDLE)
        {
            self.worked = None;
            textures.rest_card();
            let spare = std::mem::take(&mut self.spare);
            // Returning so much to the system takes a while.
            let _ = crate::background::start("return spare textures", move || drop(spare));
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
                        mask: mask.to_vec(),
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
                && active.mask.as_ref().map(Plane::len) == Some(followed.mask.len());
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
        self.sculpted = stance.sculpted;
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
                let old = self.layers.remove(&id);
                let prints = program.prints();
                self.layers.insert(
                    id,
                    Layer {
                        live: live.clone(),
                        program: Arc::new(program),
                        prints,
                        now: None,
                        since: Instant::now(),
                        shown_prints: old.as_ref().and_then(|l| l.shown_prints),
                        exact: old.as_ref().map(|l| l.exact).unwrap_or_default(),
                        shown: old.and_then(|l| l.shown),
                        failed: None,
                        empty: true,
                    },
                );
            }
            let entry = self.layers.get_mut(&id).expect("just made sure of");
            entry.empty = layer.live_mask.is_none();
            if entry.empty {
                entry.shown = None;
            }
            let program = &entry.program;
            let linear = stance.placement.linear;
            let place = (linear, stance.placement.origin);
            let now = self.shape.map(|shape| Key {
                live: match &entry.now {
                    Some(now) if known => now.live.clone(),
                    _ => Arc::new(live.without_places()),
                },
                loaded: layers.loaded(),
                size: (document.width, document.height),
                shape: shape.rest,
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
            if now != entry.now {
                entry.now = now;
                entry.since = Instant::now();
            }
        }
    }
}

fn has_live(layers: &UvLayers) -> bool {
    layers.document().layers.iter().any(|l| l.live.is_some())
}

/// What a worker needs to fill a layer.
struct Work<'a> {
    live: &'a LiveLayer,
    /// Without the channels that are kept.
    program: &'a Program,
    inputs: &'a SurfaceInputs,
    painted: Painted<'a>,
    kept: Kept,
    spare: &'a Spare,
    stop: &'a AtomicBool,
}

impl Work<'_> {
    fn on_card(&self, card: &Card) -> Option<LivePlanes> {
        if self.kept == Kept::ALL {
            return None;
        }
        let sources = self.program.sources(self.inputs, self.painted, self.stop)?;
        let plan = self.program.plan(self.inputs);
        let count = self.inputs.texels().len();
        let found = card.run(&plan, &sources, count, self.stop)?;
        found.read(|texels| {
            let (live, program) = (self.live, self.program);
            LivePlanes::of_texels(live, program, texels, self.inputs, self.kept, self.spare)
        })?
    }

    fn on_processor(&self) -> Option<LivePlanes> {
        let (width, height) = self.inputs.texels().dimensions();
        let filled = match self.kept == Kept::ALL {
            true => Filled::default(),
            false => self.program.run(self.inputs, self.painted, self.stop)?,
        };
        let whole = (0, 0, width, height);
        let (live, inputs) = (self.live, self.inputs);
        let made = LivePlanes::of_filled(live, filled, inputs, whole, self.kept, self.spare);
        Some(made)
    }
}

/// The hand-painted mask of a layer, if it is in use.
fn painted_mask(layer: &UvLayerDocument) -> Option<&Plane<f32>> {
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
    objects: Query<Standing>,
    suns: Query<&GlobalTransform, With<SunLight>>,
    #[cfg(feature = "sculpting")] sculpt: Option<Res<crate::sculpt_mode::SculptState>>,
    mut textures: Shown,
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
    for (entity, paintable, mesh, transform, seen, animation) in &objects {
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
                animation,
                placement,
                sculpted: sculpted == Some(entity),
                seen: seen.is_some_and(|seen| seen.get()),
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
    let mut shape_of = |stance: &Stance, known| {
        let shown = cache.contents(&meshes, stance.mesh)?;
        Some(Shape::of(stance, shown, &meshes, known))
    };
    live.look(painting, &stances, sun, compare.then_some(&mut shape_of));
    live.follow(painting);
    live.receive(painting, &mut cache, &mut textures, tick);
    if mode.is_some_and(|mode| mode.direct_target.is_some()) {
        // The first use on a computer compiles shaders for seconds; begin before a
        // layer waits for them.
        textures.card();
    }
    // Work on a shape that is already another would show nonsense for a moment.
    if live.job.is_none()
        && live.knows_shapes(tick)
        && let Some((next, confirms)) = live.next(painting, &stances, selected)
        && let Some(stance) = stances.get(&next.0)
    {
        live.start(
            next,
            confirms,
            &mut textures,
            painting,
            stance,
            &mut cache,
            &meshes,
        );
    }
    live.rest(&textures);
    if let Some(outbound) = outbound.as_mut() {
        let layers = live.objects.values().flat_map(|o| o.layers.values());
        let left = layers.filter(|l| l.empty && !l.has_failed()).count();
        if let Some([done, total]) = live.progress.follow(left) {
            outbound.send(BevyToUi::MaterialProgress { done, total });
        }
        if let Some(layer) = live.news(painting, selected) {
            outbound.send(BevyToUi::LiveLayerChanged { layer });
        }
        let layers = selected.and_then(|id| painting.uv_layers(id));
        pictures.update(layers.map(|l| l.document()), outbound);
    }
}

/// Whether what fills a layer has to be saved with it, because it would not come back:
/// the object cannot carry paint any more, or nothing works layers out.
pub(crate) fn keeps_planes(world: &World, object: u32, layer: u32) -> bool {
    let painting = world.get_resource::<MeshPaintingResource>();
    let live = world.get_resource::<LiveLayers>();
    live.is_none_or(|live| {
        let known = live.objects.get(&object).and_then(|o| o.layers.get(&layer));
        known.is_some_and(Layer::has_failed)
            || painting.is_some_and(|p| p.history_conflicted(object))
    })
}

/// Whether some object does not show all of its layers yet, and a picture has to wait.
/// The error tells of one that nothing is worked out for now.
pub(crate) fn ready_for_picture(world: &World) -> Result<bool, String> {
    let Some(live) = world.get_resource::<LiveLayers>() else {
        return Ok(true);
    };
    let mut objects = live.objects.values();
    if objects.any(|o| o.sculpted && o.layers.values().any(Layer::is_missing)) {
        let message = "This object's materials are worked out after sculpting. \
            Leave Sculpt mode first.";
        return Err(message.into());
    }
    let meshes = world.get_resource_ref::<Assets<Mesh>>();
    let known = meshes.is_none_or(|m| live.knows_shapes(m.last_changed()));
    let mut layers = live.objects.values().flat_map(|o| o.layers.values());
    Ok(known && !layers.any(Layer::is_missing))
}

/// Whether some layer shows a result of the graphics card that the processor is about
/// to confirm.
#[cfg(test)]
pub(crate) fn unconfirmed(world: &World) -> bool {
    let live = world.get_resource::<LiveLayers>();
    let mut objects = live.into_iter().flat_map(|l| l.objects.values());
    objects.any(|o| {
        let mut layers = o.layers.values();
        !o.sculpted && layers.any(|l| l.shown.is_some() && l.is_rough())
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_told_only_of_work_that_takes_a_while() {
        let mut progress = Progress::default();
        assert_eq!(progress.follow(0), None, "nothing to tell");
        assert_eq!(progress.follow(3), None, "it may be over in a moment");
        assert_eq!(progress.follow(0), None);
        progress.follow(3);
        progress.since = progress.since.and_then(|s| s.checked_sub(PATIENT));
        assert_eq!(progress.follow(3), Some([0, 3]));
        assert_eq!(progress.follow(3), None, "the same as before");
        assert_eq!(progress.follow(1), Some([2, 3]));
        // One that is added meanwhile counts, too.
        assert_eq!(progress.follow(2), Some([2, 4]));
        assert_eq!(progress.follow(0), Some([0, 0]));
        assert_eq!(progress.follow(1), None);
    }

    #[test]
    fn what_is_painted_comes_first_and_then_what_is_seen() {
        let bricks = built_in_materials().iter().find(|m| m.key == "bricks");
        let mut painting = MeshPaintingResource::default();
        let mut stances = HashMap::new();
        for (id, seen) in [(1, false), (2, true), (3, false), (4, true)] {
            let mut layers = UvLayers::new(16, 16).unwrap();
            let live = LiveLayer {
                graph: Some(bricks.unwrap().graph()),
                masks: Default::default(),
            };
            let add = UvLayerOp::CreateLive("Bricks".into(), live);
            layers.edit(add).unwrap();
            painting.uv_layers.insert(id, layers);
            let stance = Stance {
                mesh: AssetId::default(),
                animation: None,
                placement: Placement::default(),
                sculpted: false,
                seen,
            };
            stances.insert(id, stance);
        }
        let mut live = LiveLayers::default();
        let mut shape = |_: &Stance, _| {
            Some(Shape {
                shown: 1,
                rest: 1,
                animated: None,
            })
        };
        live.look(&painting, &stances, Vec3::Y, Some(&mut shape));
        let mut order = Vec::new();
        while let Some(((id, layer), false)) = live.next(&painting, &stances, Some(3)) {
            order.push(id);
            let object = live.objects.get_mut(&id).unwrap();
            let layer = object.layers.get_mut(&layer).unwrap();
            layer.shown = layer.now.clone();
        }
        assert_eq!(order, [3, 2, 4, 1]);
    }
}
