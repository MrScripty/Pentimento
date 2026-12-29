//! Preview projected light without an array of texture bindings. WebGL also
//! places the directional probes in this atlas. Native probes remain in
//! their own volume and can be updated independently.
mod atlas;
mod bindings;
mod library;
mod shadow;
mod tiles;

use super::{Source, rows};
use crate::look::{SceneLight, bounce::Volume, tell};
use bevy::pbr::decal::clustered::extract_decals;
use bevy::prelude::*;
use bevy::render::{ExtractSchedule, RenderApp, camera::DirtySpecializationSystems};
use bindings::{Atlas, Bindings};
use library::Shaders;
#[cfg(not(target_arch = "wasm32"))]
pub(super) use library::array;
use tiles::Tiles;

pub(in crate::look) struct PackedPlugin;

impl Plugin for PackedPlugin {
    fn build(&self, app: &mut App) {
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        let extract = bindings::extract.after(extract_decals);
        #[cfg(not(target_arch = "wasm32"))]
        let extract = extract.after(super::extract);
        render.add_systems(
            ExtractSchedule,
            (
                library::invalidate_bindings.in_set(DirtySpecializationSystems::CheckForChanges),
                extract,
            ),
        );
        let prepare = library::prepare_library.run_if(enabled);
        #[cfg(not(target_arch = "wasm32"))]
        let prepare = prepare.after(crate::look::area_shadows::change_shaders);
        app.init_resource::<Preview>()
            .init_resource::<Shaders>()
            .init_resource::<Bindings>()
            .add_systems(Last, prepare)
            .add_systems(PostUpdate, advance.after(TransformSystems::Propagate));
    }
}

#[cfg(target_arch = "wasm32")]
fn enabled() -> bool {
    true
}

#[cfg(not(target_arch = "wasm32"))]
fn enabled(patterns: Res<super::Patterns>) -> bool {
    !patterns.usable
}

pub(in crate::look) fn available(world: &World) -> bool {
    world.get_resource::<Shaders>().is_some_and(Shaders::ready)
}

#[cfg(target_arch = "wasm32")]
pub(in crate::look) fn set_grid(world: &mut World, volume: Option<Volume>) {
    let mut preview = world.resource_mut::<Preview>();
    preview.volume = volume;
    preview.dirty = true;
    preview.failed = false;
}

pub(in crate::look) fn ready_for_picture(world: &World) -> bool {
    world.get_resource::<Preview>().is_none_or(|s| !s.dirty)
        && world
            .get_resource::<Bindings>()
            .is_none_or(|s| !s.pending())
}

#[cfg(target_arch = "wasm32")]
pub(in crate::look) fn failed(world: &World) -> bool {
    world.get_resource::<Preview>().is_some_and(|s| s.failed)
}

#[derive(PartialEq)]
struct Lamp {
    id: Entity,
    rows: Mat4,
    source: Source,
    flags: u32,
    strength: f32,
    drift: f32,
    start: f32,
    elapsed: f32,
}

impl Lamp {
    fn capture(id: Entity, light: &SceneLight, place: &GlobalTransform) -> Option<Self> {
        if !light.settings.enabled {
            return None;
        }
        let pattern = light.settings.pattern.as_ref()?;
        let source = Source::of(light)?;
        let (aspect, flags) = match &source {
            Source::Slide(slide) => (
                slide.width as f32 / slide.height as f32,
                u32::from(pattern.repeat),
            ),
            Source::Net(_) => (1., 3),
        };
        Some(Self {
            id,
            rows: rows(&light.settings, pattern, place.affine(), aspect),
            source,
            flags,
            strength: pattern.strength,
            drift: pattern.drift,
            start: 0.,
            elapsed: 0.,
        })
    }

    fn continue_drift(&mut self, prior: Option<&Self>, now: f32) {
        let Some(prior) = prior else {
            self.start = now;
            return;
        };
        self.elapsed = prior.elapsed;
        self.start = prior.start;
        if prior.drift != self.drift {
            self.elapsed += (now - self.start) * prior.drift;
            self.start = now;
        }
    }
}

#[derive(Resource, Default)]
struct Preview {
    lamps: Vec<Lamp>,
    suns: shadow::Sunlight,
    tiles: Tiles,
    volume: Option<Volume>,
    generation: u64,
    dirty: bool,
    failed: bool,
}

impl Preview {
    fn update(&mut self, world: &mut World, bindings: &mut Bindings) -> Result<(), String> {
        #[cfg(not(target_arch = "wasm32"))]
        let array = {
            let native = world.resource::<super::Patterns>();
            if native.usable && !native.packed {
                if self.dirty || !self.lamps.is_empty() {
                    bindings.clear(world);
                    *self = Self::default();
                }
                return Ok(());
            }
            native.usable
        };
        #[cfg(target_arch = "wasm32")]
        let array = false;
        let generation = crate::project_generation(world);
        if self.generation != generation {
            bindings.clear(world);
            self.lamps.clear();
            self.suns = shadow::Sunlight::default();
            self.tiles = Tiles::default();
            self.generation = generation;
            self.dirty = true;
        }
        let now = world.resource::<Time>().elapsed_secs_wrapped();
        let mut lamps: Vec<_> = world
            .query::<(Entity, &SceneLight, &GlobalTransform)>()
            .iter(world)
            .filter_map(|(e, l, p)| Lamp::capture(e, l, p))
            .collect();
        lamps.sort_unstable_by_key(|l| l.id);
        for lamp in &mut lamps {
            let last = self
                .lamps
                .binary_search_by_key(&lamp.id, |l| l.id)
                .ok()
                .map(|i| &self.lamps[i]);
            lamp.continue_drift(last, now);
        }
        if lamps != self.lamps {
            self.lamps = lamps;
            self.dirty = true;
        }
        self.dirty |= self.suns.observe(world);
        bindings.show(world);
        if !self.dirty || (!array && !available(world)) {
            return Ok(());
        }
        let sources: Vec<_> = self.lamps.iter().map(|l| l.source.clone()).collect();
        // Software graphics can take far longer than 16 ms per frame.
        // Permit a little more CPU work there without blocking normal input.
        let budget = world.resource::<Time<Real>>().delta().div_f32(8.).clamp(
            std::time::Duration::from_millis(5),
            std::time::Duration::from_millis(24),
        );
        if !self.tiles.prepare(&sources, budget)? {
            return Ok(());
        }
        if !self
            .suns
            .prepare(world, web_time::Instant::now() + budget)?
        {
            return Ok(());
        }
        if self.lamps.is_empty() && self.volume.is_none() && self.suns.ready.is_empty() {
            bindings.clear(world);
        } else {
            let data = atlas::pack(
                self.volume.as_ref(),
                &self.lamps,
                &self.tiles,
                &self.suns.ready,
                crate::graphics_limits::texture_edge(world),
            )?;
            debug!(
                "Atlas {}x{} for {} suns, {} images",
                data.width(),
                data.height(),
                self.suns.ready.len(),
                self.lamps.len()
            );
            let image = world.resource_mut::<Assets<Image>>().add(data);
            let lights = self.lamps.iter().map(|l| l.id).collect();
            bindings.replace(
                world,
                Atlas {
                    image,
                    lights,
                    array,
                },
            );
        }
        self.dirty = false;
        self.failed = false;
        Ok(())
    }
}

fn advance(world: &mut World) {
    world.resource_scope(|world, mut preview: Mut<Preview>| {
        world.resource_scope(|world, mut bindings: Mut<Bindings>| {
            if let Err(reason) = preview.update(world, &mut bindings) {
                preview.dirty = false;
                preview.failed = true;
                bindings.clear(world);
                tell(
                    world,
                    format!("Could not preview the scene's lighting. {reason}"),
                );
            }
        });
    });
}
