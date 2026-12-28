//! WebAssembly cooperatively advances the shared diffuse integrator.
//! Uploads and the lifetime of the lightmap belong to the atlas renderer.
use super::{
    watch::{Change, Inputs, observe},
    *,
};
use crate::export::tracer::indirect::{Bake, Field, Incremental};
use crate::look::{light_pattern::packed, tell};
use bevy::render::RenderApp;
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

#[derive(Resource, Default)]
pub(super) struct Preview {
    pub(super) inputs: Inputs,
    pub(super) change: Change,
    generation: u64,
    state: BounceStatus,
    due: Option<Instant>,
    job: Option<Incremental>,
    cache: Option<Field>,
}

impl Preview {
    pub fn status(&self) -> BounceStatus {
        match self.state {
            BounceStatus::Off => BounceStatus::Baking,
            state => state,
        }
    }

    fn update(&mut self, world: &mut World) -> Result<(), String> {
        let generation = crate::project_generation(world);
        let enabled = self.inputs.settings.enabled;
        let strength = self.inputs.settings.strength;
        if self.change == Change::Strength
            && self.generation == generation
            && let Some(field) = &self.cache
        {
            packed::set_grid(world, Some(Volume::encode(field, strength)?));
            self.state = BounceStatus::Ready;
            return Ok(());
        }
        if self.change != Change::None || self.generation != generation {
            self.job = None;
            self.cache = None;
            if self.generation != generation || !enabled {
                packed::set_grid(world, None);
                self.generation = generation;
            }
            self.state = if enabled {
                BounceStatus::Baking
            } else {
                BounceStatus::Off
            };
            self.due = enabled.then(|| Instant::now() + Duration::from_millis(160));
        }
        if !enabled {
            return Ok(());
        }
        if self.due.is_some_and(|t| Instant::now() >= t) {
            if !packed::available(world) {
                self.state = BounceStatus::Unavailable;
                return Ok(());
            }
            #[cfg(feature = "mesh_painting")]
            if !crate::live_layers::ready_for_picture(world).unwrap_or(false) {
                return Ok(());
            }
            self.due = None;
            self.job = Bake::capture(world)?.incremental()?;
            if self.job.is_none() {
                packed::set_grid(world, None);
                self.state = BounceStatus::Ready;
            }
            return Ok(());
        }
        let Some(job) = self.job.as_mut() else {
            return Ok(());
        };
        let until = Instant::now() + Duration::from_millis(5);
        if job.advance(|| Instant::now() >= until) {
            let field = self.job.take().unwrap().finish();
            let volume = Volume::encode(&field, strength)?;
            self.cache = field.reusable().then_some(field);
            packed::set_grid(world, Some(volume));
            self.state = BounceStatus::Ready;
        }
        Ok(())
    }
}

fn advance(world: &mut World) {
    world.resource_scope(|world, mut preview: Mut<Preview>| {
        if let Err(reason) = preview.update(world) {
            preview.state = BounceStatus::Failed;
            tell(
                world,
                format!("Bounced light could not be updated. {reason}"),
            );
        }
    });
}
