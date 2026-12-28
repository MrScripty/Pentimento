//! Rebuild only when an input to diffuse lighting changes. Camera motion,
//! selection, post-processing and the volume's own texture are independent.
use super::super::{area_shadows::Shaders, picture::Prepared, rehearsal, tell};
use super::{
    volume::Volume,
    watch::{Change, Inputs, observe},
    *,
};
use crate::background::Job;
use crate::export::tracer::indirect::{Bake, Field};
use bevy::light::IrradianceVolume;
use bevy::render::{RenderApp, renderer::RenderDevice};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use web_time::{Duration, Instant};

pub(in crate::look) struct BouncePlugin;

impl Plugin for BouncePlugin {
    fn build(&self, app: &mut App) {
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        app.init_resource::<Preview>().add_systems(
            PostUpdate,
            (observe, advance)
                .chain()
                .before(TransformSystems::Propagate),
        );
    }
}

enum Source {
    Capture(Box<Bake>),
    Reuse(Arc<Field>),
}

struct Calculated {
    volume: Volume,
    cache: Option<Arc<Field>>,
}

struct Worker {
    cancel: Arc<AtomicBool>,
    job: Job<Result<Option<Calculated>, String>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct Pending {
    volume: IrradianceVolume,
    place: Transform,
    rehearsal: Option<(Entity, Entity)>,
    quiet: u32,
    since: Instant,
}

#[derive(Resource, Default)]
pub(super) struct Preview {
    pub(super) inputs: Inputs,
    pub(super) change: Change,
    generation: u64,
    state: BounceStatus,
    due: Option<Instant>,
    worker: Option<Worker>,
    cache: Option<Arc<Field>>,
    pending: Option<Pending>,
    shown: Option<Entity>,
}

impl Preview {
    pub fn status(&self) -> BounceStatus {
        match self.state {
            BounceStatus::Off => BounceStatus::Baking,
            other => other,
        }
    }

    fn clear(&mut self, world: &mut World) {
        if let Some(probe) = self.shown.take() {
            world.despawn(probe);
        }
    }

    fn discard_rehearsal(&mut self, world: &mut World) {
        if let Some(pending) = self.pending.take()
            && let Some((camera, probe)) = pending.rehearsal
        {
            world.despawn(camera);
            world.despawn(probe);
        }
    }

    fn reset(&mut self, world: &mut World) {
        if let Some(worker) = &self.worker {
            worker.cancel.store(true, Ordering::Relaxed);
        }
        self.discard_rehearsal(world);
        let generation = crate::project_generation(world);
        if generation != self.generation || self.change != Change::Strength {
            self.cache = None;
        }
        if generation != self.generation || !self.inputs.settings.enabled {
            self.generation = generation;
            self.clear(world);
        }
        if self.inputs.settings.enabled {
            self.due = Some(if self.cache.is_some() {
                Instant::now()
            } else {
                Instant::now() + Duration::from_millis(160)
            });
            self.state = BounceStatus::Baking;
        } else {
            self.due = None;
            self.state = BounceStatus::Off;
        }
    }

    fn update(&mut self, world: &mut World) -> Result<(), String> {
        if self.change != Change::None || self.generation != crate::project_generation(world) {
            self.reset(world);
        }
        if let Some(worker) = &self.worker {
            let result = worker.job.poll();
            if matches!(result, Ok(None)) {
                return Ok(());
            }
            let cancelled = worker.cancel.load(Ordering::Relaxed);
            self.worker = None;
            if !cancelled {
                let Some(Calculated { volume, cache }) =
                    result.map_err(|e| e.to_string())?.expect("completed job")?
                else {
                    self.clear(world);
                    self.state = BounceStatus::Ready;
                    return Ok(());
                };
                self.cache = cache;
                self.prepare(world, volume)?;
            }
        }
        if self.due.is_some_and(|t| Instant::now() >= t) {
            // Recipe-only projects recover their texture planes in the
            // background. Keep the last good volume until those are usable.
            #[cfg(feature = "mesh_painting")]
            if !crate::live_layers::ready_for_picture(world).unwrap_or(false) {
                return Ok(());
            }
            self.due = None;
            let limit = world
                .resource::<RenderDevice>()
                .limits()
                .max_texture_dimension_3d;
            let source = match self.cache.clone() {
                Some(field) => Source::Reuse(field),
                None => Source::Capture(Box::new(Bake::capture(world)?)),
            };
            let strength = self.inputs.settings.strength;
            let cancel = Arc::new(AtomicBool::new(false));
            let signal = cancel.clone();
            let job = Job::start("Bounced light", move || {
                let field = match source {
                    Source::Reuse(field) => field,
                    Source::Capture(bake) => match bake.calculate(&signal, limit)? {
                        Some(field) => Arc::new(field),
                        None => return Ok(None),
                    },
                };
                Ok(Some(Calculated {
                    volume: Volume::encode(&field, strength)?,
                    cache: field.reusable().then_some(field),
                }))
            });
            self.worker = Some(Worker { job, cancel });
        }
        if self.pending.is_some() {
            self.show_when_ready(world)?;
        }
        Ok(())
    }

    fn prepare(&mut self, world: &mut World, data: Volume) -> Result<(), String> {
        let voxels = world.resource_mut::<Assets<Image>>().add(data.image);
        let volume = IrradianceVolume {
            voxels,
            intensity: data.intensity,
            ..default()
        };
        let rehearsal = if self.shown.is_none() {
            let (camera, hidden) = rehearsal::practise_volume(world)
                .ok_or("The view needs a camera to display bounced light")?;
            let probe = world.spawn((hidden, volume.clone())).id();
            Some((camera, probe))
        } else {
            None
        };
        self.pending = Some(Pending {
            volume,
            place: data.place,
            rehearsal,
            quiet: 0,
            since: Instant::now(),
        });
        Ok(())
    }

    fn show_when_ready(&mut self, world: &mut World) -> Result<(), String> {
        let pending = self.pending.as_mut().unwrap();
        if pending.since.elapsed() > Duration::from_secs(30) {
            return Err("The graphics device could not prepare the bounced light shaders".into());
        }
        let ready = world.resource::<Prepared>().now() && world.resource::<Shaders>().ready();
        pending.quiet = if ready { pending.quiet + 1 } else { 0 };
        if pending.quiet < 6 {
            return Ok(());
        }
        let pending = self.pending.take().unwrap();
        let probe = if let Some((camera, probe)) = pending.rehearsal {
            world.despawn(camera);
            probe
        } else {
            self.shown.unwrap()
        };
        world
            .entity_mut(probe)
            .insert((pending.volume, pending.place));
        self.shown = Some(probe);
        self.state = BounceStatus::Ready;
        Ok(())
    }
}

fn advance(world: &mut World) {
    world.resource_scope(|world, mut preview: Mut<Preview>| {
        if let Err(reason) = preview.update(world) {
            preview.discard_rehearsal(world);
            preview.state = BounceStatus::Failed;
            tell(
                world,
                format!("Bounced light could not be updated. {reason}"),
            );
        }
    });
}
