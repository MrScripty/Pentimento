//! Lets painted objects rest that nobody works on.
//!
//! The numbers of an object's layers take a hundred megabytes and more, and a scene has
//! many objects. Those of an object that was left alone for a moment are packed without
//! loss on a thread, and only that small form stays. Whoever looks at them opens them
//! again without knowing. For an object that is chosen to be painted, a thread does that
//! before anybody has to wait for it.

use bevy::prelude::*;
use painting::plane::Plane;
use painting::relief::Relief;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::background::{Job, discard};
use crate::live_layers::LiveLayers;
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{AwakePaint, MeshPaintTexture, MeshPaintingResource};
use crate::painted_relief::PaintedRelief;

/// How long an object is left alone before it rests.
const CALM: Duration = Duration::from_secs(1);

/// When an object was last seen at work, and the layers it had then.
struct Awake {
    changes: [u64; 2],
    since: Instant,
    /// Packing it was no use.
    is_in_vain: bool,
}

/// An object whose small form is being made.
struct Packing {
    object: u32,
    changes: [u64; 2],
    /// The open numbers come back, so that a thread can free them.
    job: Job<(AwakePaint, bool)>,
}

/// The pixels that brushes show, and a copy that is theirs alone.
type OwnPixels = (Plane<[f32; 4]>, Vec<[f32; 4]>);

/// An object that is opened for work.
struct Opening {
    object: u32,
    job: Job<Option<OwnPixels>>,
}

#[derive(Resource, Default)]
pub(crate) struct Resting {
    awake: HashMap<u32, Awake>,
    packing: Option<Packing>,
    opening: Option<Opening>,
    selected: Option<u32>,
}

impl Resting {
    /// Take the small form of an object, unless somebody came back to it meanwhile.
    fn receive(&mut self, painting: &mut MeshPaintingResource, is_busy: impl Fn(u32) -> bool) {
        let Some(packing) = &self.packing else {
            return;
        };
        let packed = match packing.job.poll() {
            Ok(None) => return,
            Ok(packed) => packed,
            Err(_) => None,
        };
        let Packing {
            object, changes, ..
        } = self.packing.take().expect("checked above");
        let now = painting.uv_layers(object).map(|l| l.changes());
        if let Some((paint, shares)) = packed {
            if now == Some(changes) && !is_busy(object) {
                painting.rest(object, shares);
            }
            discard(paint);
        }
        if let Some(awake) = self.awake.get_mut(&object) {
            awake.is_in_vain = painting.is_awake(object);
        }
    }

    /// Open the paint of the chosen object, and give its brushes pixels of their own
    /// whenever they show those of the layer.
    fn choose(
        &mut self,
        painting: &mut MeshPaintingResource,
        selected: Option<u32>,
        relief: Option<Arc<Relief>>,
    ) {
        if let Some(opening) = &self.opening
            && let Ok(opened) | Err(opened) = opening.job.poll().map_err(|_| Some(None))
            && let Some(opened) = opened
        {
            if let Some((of, pixels)) = opened {
                painting.own_pixels(opening.object, &of, pixels);
            }
            self.opening = None;
        }
        let is_new = self.selected != selected;
        let shared = selected.and_then(|id| painting.pixels_to_own(id));
        if self.opening.is_some() || !is_new && shared.is_none() {
            return;
        }
        self.selected = selected;
        let layers = selected.and_then(|id| Some((id, painting.uv_layers(id)?.document())));
        let Some((object, layers)) = layers else {
            return;
        };
        let layers = is_new.then(|| layers.clone());
        let job = Job::start("Opening paint", move || {
            layers.iter().for_each(|layers| layers.open());
            relief.iter().for_each(|relief| relief.open());
            shared.map(|pixels| (pixels.clone(), pixels.to_vec()))
        });
        self.opening = Some(Opening { object, job });
    }
}

/// Runs after everything that shows paint, so that nothing is left to be drawn.
pub(crate) fn rest_objects(
    mut resting: ResMut<Resting>,
    mut painting: ResMut<MeshPaintingResource>,
    mut live: ResMut<LiveLayers>,
    mode: Option<Res<crate::PaintMode>>,
    #[cfg(feature = "sculpting")] sculpt: Option<Res<crate::sculpt_mode::SculptState>>,
    objects: Query<(
        Entity,
        &PaintableMesh,
        &MeshPaintTexture,
        Option<&PaintedRelief>,
    )>,
) {
    #[cfg(feature = "sculpting")]
    let sculpted = sculpt.and_then(|state| state.target_entity);
    #[cfg(not(feature = "sculpting"))]
    let sculpted: Option<Entity> = None;
    let chosen = mode.and_then(|mode| mode.direct_target);
    let resting = resting.bypass_change_detection();
    let painting = painting.bypass_change_detection();
    let live = live.bypass_change_detection();
    let selected = chosen.and_then(|entity| objects.get(entity).ok());
    let id = selected.map(|(_, paintable, ..)| paintable.mesh_id);
    let relief = selected.and_then(|(.., relief)| relief.map(|r| r.relief.clone()));
    resting.choose(painting, id, relief);

    let mut is_busy = HashMap::new();
    for (entity, paintable, texture, _) in &objects {
        let id = paintable.mesh_id;
        let busy = [chosen, sculpted].contains(&Some(entity))
            || texture.needs_full_upload
            || !painting.is_at_rest(id)
            || live.is_busy(id);
        is_busy.insert(id, busy);
    }
    resting.receive(painting, |id| is_busy.get(&id) != Some(&false));

    let now = Instant::now();
    resting.awake.retain(|id, _| is_busy.contains_key(id));
    let mut longest: Option<(u32, Instant)> = None;
    for (id, busy) in is_busy {
        let Some(changes) = painting.uv_layers(id).map(|l| l.changes()) else {
            continue;
        };
        if !painting.is_awake(id) {
            resting.awake.remove(&id);
            continue;
        }
        let awake = resting.awake.entry(id).or_insert(Awake {
            changes,
            since: now,
            is_in_vain: false,
        });
        if busy || awake.changes != changes {
            *awake = Awake {
                changes,
                since: now,
                is_in_vain: false,
            };
        }
        if !awake.is_in_vain && longest.is_none_or(|(_, since)| awake.since < since) {
            longest = Some((id, awake.since));
        }
    }
    let longest = longest.filter(|(_, since)| now - *since >= CALM);
    if resting.packing.is_none()
        && let Some((object, _)) = longest
        && let Some(paint) = painting.awake(object)
    {
        live.forget_look(object);
        let mut all = objects.iter();
        let relief = all.find(|(_, paintable, ..)| paintable.mesh_id == object);
        let relief = relief.and_then(|(.., relief)| relief.map(|r| r.relief.clone()));
        resting.packing = Some(Packing {
            object,
            changes: resting.awake[&object].changes,
            job: Job::start("Packing paint", move || {
                painting::threads::calmly();
                relief.iter().for_each(|relief| relief.rest());
                let shares = paint.pack();
                (paint, shares)
            }),
        });
    }
}
