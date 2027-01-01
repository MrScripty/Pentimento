//! The Render page: a path traced view of the scene, and the tools for looking at it.
//!
//! The page is a mode beside Object, Paint and Sculpt. Objects and lights are selected and
//! moved here as in Object mode. A [`worker`] traces a copy of the scene, so that editing
//! never waits for it. This module decides what the worker has to know: another scene when
//! objects changed, other light, or only another view.
mod area;
mod drag;
mod lamps;
mod mixer;
mod show;
mod snapshots;
mod worker;

use crate::export::tracer::{Lighting, Looks, Snapshot, live_camera};
use crate::look::{
    SceneLook,
    watch::{Changes, Seen},
};
use crate::{EditModeState, OutboundUiMessages};
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::window::PrimaryWindow;
use pentimento_ipc::{
    BevyToUi, Comparison, EditMode, RenderPageCommand, RenderPageState, RenderTool, Solo,
    TraceDevice, TracePhase, TraceProgress, TracedView,
};
use pentimento_renderer as render;
pub(crate) use snapshots::forget;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use worker::{Shot, Worker};

/// Copying the scene may take this share of the time.
const COPYING: u32 = 5;
/// How long an outdated picture stays while the camera moves.
const OUTDATED: Duration = Duration::from_millis(400);
/// A scene that is not ready yet is asked for again after this time.
const RETRY: Duration = Duration::from_millis(500);

#[derive(Resource, Default)]
pub(crate) struct RenderPage {
    view: TracedView,
    tool: RenderTool,
    dragged: Option<[f32; 4]>,
    /// An interface has asked for the state.
    wanted: bool,
    last: Option<RenderPageState>,
    chosen_by: Option<ChosenBy>,
    progress: TraceProgress,
    stale: Stale,
    /// Objects with another finish since the scene was copied.
    finished: HashSet<Entity>,
    live: Option<Live>,
    solo: Option<Solo>,
    snapshots: Vec<snapshots::Kept>,
    last_snapshot: u32,
    comparison: Option<Comparison>,
    mixer: Option<mixer::Mixer>,
}

/// What the worker does not know yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Stale {
    objects: bool,
    /// Only values of materials.
    looks: bool,
    light: bool,
}

/// The traced view while the page is open.
struct Live {
    worker: Worker,
    /// The objects that the worker has, and whether paint decides about their finish.
    objects: Vec<(Entity, bool)>,
    /// Whether the scene was copied without its ground, for a transparent background, and
    /// for how long the shutter was open.
    taken: (bool, f32),
    /// The scene must not be copied before.
    not_before: Instant,
    /// Whether [observe] has run since the page was opened. All that changed while it was
    /// closed is new to it, so a copy that is made earlier would be made twice.
    observed: bool,
    sent: Option<Shot>,
    /// When the camera left the view that is on the screen.
    outdated: Option<Instant>,
    /// View of the picture on the screen.
    shown: u64,
}

impl RenderPage {
    /// Whether a drag in the scene belongs to the tool instead of objects and handles.
    pub fn takes_drags(&self) -> bool {
        matches!(
            self.tool,
            RenderTool::Region | RenderTool::Aim | RenderTool::Highlight
        )
    }
}

pub(crate) struct RenderPagePlugin;

impl Plugin for RenderPagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RenderPage>()
            .init_resource::<drag::Drag>()
            .add_plugins(show::ShowPlugin)
            .add_systems(
                Update,
                (
                    (drag::read, (area::drag_region, lamps::place))
                        .chain()
                        .after(crate::picking::clicks::resolve)
                        .before(crate::selection::handle_click_selection),
                    observe.run_if(|page: Res<RenderPage>| page.live.is_some()),
                ),
            )
            .add_systems(PostUpdate, trace.before(TransformSystems::Propagate))
            .add_systems(Last, publish);
    }
}

pub(crate) fn dispatch(world: &mut World, command: &RenderPageCommand) {
    if !world.contains_resource::<RenderPage>() {
        return;
    }
    if let Err(message) = follow_command(world, command) {
        // The interface may show what was refused, so it is told the state again.
        world.resource_mut::<RenderPage>().last = None;
        tell(world, message);
    }
}

fn follow_command(world: &mut World, command: &RenderPageCommand) -> Result<(), String> {
    let mut page = world.resource_mut::<RenderPage>();
    let page = &mut *page;
    match command {
        RenderPageCommand::GetState => (page.wanted, page.last) = (true, None),
        RenderPageCommand::SetView(next) => {
            next.validate()?;
            if page.view.paused != next.paused
                && let Some(live) = &page.live
            {
                live.worker.pause(next.paused);
            }
            if page.view.device != next.device {
                page.chosen_by = Some(ChosenBy::Artist);
                warm_up(next.device);
            }
            page.view = *next;
        }
        RenderPageCommand::SetTool(tool) => {
            (page.tool, page.dragged) = (*tool, None);
            if let Some(mut look) = world.get_resource_mut::<SceneLook>() {
                look.picking_focus = *tool == RenderTool::Focus;
            }
        }
        RenderPageCommand::Restart => {
            page.stale = Stale {
                objects: true,
                looks: false,
                light: true,
            };
            if let Some(live) = &mut page.live {
                (live.sent, live.not_before) = (None, Instant::now());
            }
        }
        RenderPageCommand::SetSolo(solo) => {
            if page.solo != *solo {
                page.solo.clone_from(solo);
                page.stale.light = true;
            }
        }
        RenderPageCommand::TakeSnapshot => snapshots::take(world)?,
        RenderPageCommand::RenameSnapshot { id, name } => snapshots::rename(page, *id, name)?,
        RenderPageCommand::RemoveSnapshot { id } => snapshots::remove(page, *id)?,
        RenderPageCommand::RestoreSnapshot { id } => snapshots::restore(world, *id)?,
        RenderPageCommand::Compare(with) => snapshots::compare(page, *with)?,
        RenderPageCommand::CaptureLights { samples } => mixer::open(page, *samples)?,
        RenderPageCommand::SetMix(mix) => mixer::set(page, mix)?,
        RenderPageCommand::ApplyMix => mixer::apply(world)?,
        RenderPageCommand::CloseMixer => mixer::close(page),
    }
    Ok(())
}

fn tell(world: &mut World, message: String) {
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::Error {
            code: "render_page_rejected".into(),
            message,
        });
    }
}

/// Note what changed in the scene since it was copied.
#[allow(clippy::type_complexity)]
fn observe(
    mut changes: Changes,
    mut seen: Local<Seen>,
    mut next: Local<Seen>,
    mut medium: Local<Option<pentimento_ipc::Medium>>,
    #[cfg(feature = "mesh_painting")] finishes: Query<
        Entity,
        Or<(
            Changed<crate::surface_shading::OwnSurface>,
            Changed<crate::surface_shading::ShownShading>,
        )>,
    >,
    canvases: Query<
        (),
        (
            With<crate::CanvasPlane>,
            Or<(Changed<Transform>, Changed<Visibility>)>,
        ),
    >,
    waves: Query<(), Changed<crate::waves::Waves>>,
    mut without: RemovedComponents<crate::waves::Waves>,
    mut page: ResMut<RenderPage>,
) {
    if let Some(live) = &mut page.bypass_change_detection().live {
        live.observed = true;
    }
    let waves = !waves.is_empty() | (without.read().count() > 0);
    let altered = changes.collect(&mut next);
    if altered.objects || !seen.same_objects(&next) {
        page.stale.objects = true;
    }
    if altered.looks || waves {
        page.stale.looks = true;
    }
    #[cfg(feature = "mesh_painting")]
    if !finishes.is_empty() {
        page.stale.looks = true;
        page.finished.extend(&finishes);
    }
    let same_medium = changes.look.medium == *medium;
    if altered.lights || !canvases.is_empty() || !same_medium || !seen.same_light(&next) {
        page.stale.light = true;
    }
    if !same_medium {
        medium.clone_from(&changes.look.medium);
    }
    std::mem::swap(&mut *seen, &mut *next);
}

/// Keep the worker informed, and bring its pictures to the screen.
fn trace(world: &mut World) {
    // Painting on a canvas opens over this page without leaving it first.
    if world
        .get_resource::<crate::PaintMode>()
        .is_some_and(|paint| paint.active)
        && let Some(mut mode) = world.get_resource_mut::<EditModeState>()
        && mode.mode == EditMode::Render
    {
        mode.mode = EditMode::None;
    }
    let open = world
        .get_resource::<EditModeState>()
        .is_some_and(|m| m.mode == EditMode::Render);
    if !open {
        let mut page = world.resource_mut::<RenderPage>();
        if page.live.take().is_some() {
            page.progress = TraceProgress::default();
            (page.tool, page.dragged) = (RenderTool::Select, None);
            (page.solo, page.comparison, page.mixer) = (None, None, None);
            show::hide(world);
        }
        return;
    }
    world.resource_scope(|world, mut page: Mut<RenderPage>| follow(world, &mut page));
}

fn follow(world: &mut World, page: &mut RenderPage) {
    if !page.view.traced {
        if let Some(mixer) = &mut page.mixer {
            mixer.show_again();
        }
        if let Some(live) = &mut page.live {
            // The scene stays with the worker, so that the picture is soon back.
            live.worker.pause(true);
            live.sent = None;
            show::hide(world);
        }
        if page.progress.phase != TracePhase::Idle {
            page.progress = TraceProgress::default();
        }
        return;
    }
    if page.live.as_ref().is_some_and(|live| live.worker.is_dead()) {
        page.live = None;
        page.view.traced = false;
        return tell(world, "The traced view ended unexpectedly.".into());
    }
    if page.live.is_none() {
        if page.chosen_by != Some(ChosenBy::Artist) {
            page.chosen_by = Some(ChosenBy::Editor);
            page.view.device = fastest(world);
        }
        warm_up(page.view.device);
        match Worker::start() {
            Ok(worker) => {
                page.live = Some(Live {
                    worker,
                    objects: Vec::new(),
                    taken: (false, 0.0),
                    not_before: Instant::now(),
                    observed: false,
                    sent: None,
                    outdated: None,
                    shown: 0,
                });
                page.stale.objects = true;
            }
            Err(message) => {
                page.view.traced = false;
                return tell(world, message);
            }
        }
    }
    let Some(live) = &mut page.live else { return };
    let look = world.resource::<SceneLook>();
    let taken = (look.render.transparent, look.view.shutter);
    if taken != live.taken {
        page.stale.objects = true;
    }
    let stale = page.stale;
    if live.sent.is_none() {
        live.worker.pause(page.view.paused);
    }
    live.worker.show(page.view.pass);
    // An open mixer shows the scene as it was captured.
    let captured = page.mixer.as_ref().is_some_and(|m| m.is_captured());
    let may_copy = live.observed && live.worker.is_free() && Instant::now() >= live.not_before;
    if stale.objects && !captured && may_copy {
        let begun = Instant::now();
        let profile = world.resource::<SceneLook>().render;
        match Snapshot::with_profile(world, profile) {
            Ok(mut scene) => {
                if let Some(solo) = &page.solo {
                    scene.only(solo);
                }
                live.objects = scene.objects(world);
                live.worker.scene(scene);
                page.stale = Stale::default();
                page.finished.clear();
                live.taken = taken;
                live.not_before = Instant::now() + begun.elapsed() * COPYING;
            }
            Err(message) => {
                live.not_before = Instant::now() + RETRY;
                page.progress = TraceProgress {
                    phase: TracePhase::Preparing,
                    message: Some(message),
                    ..Default::default()
                };
            }
        }
    }
    if page.stale.looks && !page.stale.objects && !captured {
        match Looks::of(world, &live.objects, &page.finished) {
            Some(looks) => {
                live.worker.looks(looks);
                page.finished.clear();
            }
            None => page.stale.objects = true,
        }
        page.stale.looks = false;
    }
    let shot = match view(world, &page.view, live.sent.as_ref()) {
        Ok(shot) => shot,
        Err(message) => {
            page.progress = TraceProgress {
                phase: TracePhase::Failed,
                message: Some(message),
                ..Default::default()
            };
            return;
        }
    };
    if let Some(mixer) = &mut page.mixer {
        // The scene has to be with the worker first.
        if !captured && page.stale.objects {
            return;
        }
        if let Err(message) = mixer::follow(world, &mut page.stale, mixer, live, &shot) {
            page.mixer = None;
            return tell(world, message);
        }
        return present_mix(world, page);
    }
    let exposed = |s: &Shot| s.settings.exposure;
    let other_light = live.sent.as_ref().map(exposed) != Some(exposed(&shot));
    if (page.stale.light || other_light) && !page.stale.objects {
        match Lighting::capture(world) {
            Ok(mut light) => {
                if let Some(solo) = &page.solo {
                    light.only(solo);
                }
                live.worker.light(light, shot.settings.clone());
            }
            Err(message) => return tell(world, message),
        }
        page.stale.light = false;
    }
    if live.sent.as_ref().map(|s| s.number) != Some(shot.number) {
        live.outdated.get_or_insert_with(Instant::now);
        live.worker.shot(shot.clone());
        live.sent = Some(shot);
    }
    let (picture, progress) = live.worker.news();
    if let Some(mut progress) = progress {
        let editors = page.chosen_by == Some(ChosenBy::Editor);
        if progress.phase == TracePhase::Failed && editors && page.view.device == TraceDevice::Gpu {
            page.view.device = TraceDevice::Cpu;
            let reason = progress.message.take().unwrap_or_default();
            tell(world, format!("The processor traces this scene. {reason}"));
            progress.phase = TracePhase::Preparing;
        }
        page.progress = progress;
    }
    let newest = live.sent.as_ref().map_or(0, |s| s.number);
    if let Some(picture) = picture {
        live.shown = picture.shot;
        // A camera in motion is always a little ahead of the picture.
        live.outdated = (picture.shot != newest).then(Instant::now);
        show::show(world, picture.size, picture.rgba, picture.place);
    } else if live
        .outdated
        .is_some_and(|since| since.elapsed() > OUTDATED)
        && live.shown != newest
    {
        show::hide(world);
        live.outdated = None;
    }
    snapshots::show(world, page);
}

/// Bring the picture of the mixer to the screen.
fn present_mix(world: &mut World, page: &mut RenderPage) {
    let (Some(live), Some(mixer)) = (&mut page.live, &mut page.mixer) else {
        return;
    };
    let (picture, progress) = live.worker.news();
    if let Some(progress) = progress {
        if progress.phase == TracePhase::Failed {
            let message = progress.message.unwrap_or_default();
            mixer::close(page);
            return tell(world, message);
        }
        page.progress = progress;
    }
    if let Some(now) = live.worker.captured() {
        (mixer.state.captured, mixer.state.ready) = (now.share, now.ready);
    }
    live.outdated = None;
    if mixer.state.moved {
        show::hide(world);
    } else if let Some(picture) = picture.filter(|_| mixer.state.ready) {
        live.shown = picture.shot;
        show::show(world, picture.size, picture.rgba, picture.place);
    }
    snapshots::show(world, page);
}

/// What to trace now. It has the number of the last view if it is the same.
fn view(world: &mut World, of: &TracedView, last: Option<&Shot>) -> Result<Shot, String> {
    let mut windows = world.query_filtered::<&Window, With<PrimaryWindow>>();
    let window = windows.iter(world).next().ok_or("There is no window")?;
    let (logical, pixels) = (window.size(), window.physical_size());
    let free = world
        .get_resource::<crate::FrontendUiLayout>()
        .map_or([0., 0., 1., 1.], |layout| {
            area::free(&layout.regions, logical)
        });
    let place = area::both(free, of.region).ok_or("The region is behind the panels.")?;
    let profile = world.resource::<SceneLook>().render;
    let (mut settings, mut view) = live_camera(world, profile)?;
    let frame = [pixels.x, pixels.y].map(|v| v.div_ceil(of.coarseness).max(1));
    let at = [0, 1].map(|i| (place[i] * frame[i] as f32) as u32);
    let end = [0, 1].map(|i| ((place[i + 2] * frame[i] as f32).ceil() as u32).min(frame[i]));
    (settings.width, settings.height) = (
        end[0].saturating_sub(at[0]).max(1),
        end[1].saturating_sub(at[1]).max(1),
    );
    settings.samples = of.samples;
    // There is nothing behind the window that could shine through.
    settings.transparent = false;
    view.crop = Some(render::Crop { frame, at });
    let same = last
        .filter(|last| last.settings == settings && last.view == view && last.device == of.device);
    // Numbers go on after the page was left, for pictures that are still on their way.
    static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let number = same.map_or_else(
        || NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        |last| last.number,
    );
    Ok(Shot {
        number,
        settings,
        view,
        device: of.device,
        place,
    })
}

/// Who chose the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChosenBy {
    /// The editor, for this computer. It takes another one for what this one cannot trace.
    Editor,
    Artist,
}

/// A separate graphics card traces many times faster than the processor. One that is part
/// of the processor may not, so that is left to the artist.
fn fastest(world: &World) -> TraceDevice {
    let separate = world
        .get_resource::<RenderAdapterInfo>()
        .is_some_and(|info| info.device_type == wgpu::DeviceType::DiscreteGpu);
    match separate && render::GPU_ENABLED {
        true => TraceDevice::Gpu,
        false => TraceDevice::Cpu,
    }
}

/// What traces a picture that is saved.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Saving {
    pub device: render::RenderDevice,
    /// The artist chose it, so nothing else may take its place.
    pub fixed: bool,
}

impl Saving {
    pub const CPU: Self = Self {
        device: render::RenderDevice::Cpu,
        fixed: true,
    };
}

/// The device of the page, if an interface has one.
pub(crate) fn saving(world: &World) -> Saving {
    let Some(page) = world
        .get_resource::<RenderPage>()
        .filter(|page| page.wanted)
    else {
        return Saving::CPU;
    };
    let device = match page.chosen_by {
        Some(_) => page.view.device,
        None => fastest(world),
    };
    Saving {
        device: worker::device(device),
        fixed: page.chosen_by == Some(ChosenBy::Artist),
    }
}

/// Let the graphics card get ready while the scene is copied.
fn warm_up(device: TraceDevice) {
    if device == TraceDevice::Gpu {
        // The worker reports what goes wrong when it needs the card.
        std::thread::spawn(render::prepare_gpu);
    }
}

fn devices() -> Vec<TraceDevice> {
    let mut devices = vec![TraceDevice::Cpu];
    if render::GPU_ENABLED {
        devices.push(TraceDevice::Gpu);
    }
    devices
}

fn publish(
    mut page: ResMut<RenderPage>,
    look: Option<Res<SceneLook>>,
    outbound: Option<ResMut<OutboundUiMessages>>,
) {
    if page.tool == RenderTool::Focus && look.is_some_and(|look| !look.picking_focus) {
        page.tool = RenderTool::Select;
    }
    let Some(mut outbound) = outbound.filter(|_| page.wanted) else {
        return;
    };
    let now = RenderPageState {
        view: page.view,
        tool: page.tool,
        progress: page.progress.clone(),
        dragged: page.dragged,
        devices: devices(),
        solo: page.solo.clone(),
        snapshots: page.snapshots.iter().map(|s| s.info.clone()).collect(),
        comparison: page.comparison,
        mixer: page.mixer.as_ref().map(|m| m.state.clone()),
    };
    if page.last.as_ref() != Some(&now) {
        page.last = Some(now.clone());
        outbound.send(BevyToUi::RenderPageChanged(Box::new(now)));
    }
}

#[cfg(test)]
mod tests;
