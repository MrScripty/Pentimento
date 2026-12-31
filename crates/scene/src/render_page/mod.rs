//! The Render page: a path traced view of the scene, and the tools for looking at it.
//!
//! The page is a mode beside Object, Paint and Sculpt. Objects and lights are selected and
//! moved here as in Object mode. A [`worker`] traces a copy of the scene, so that editing
//! never waits for it. This module decides what the worker has to know: another scene when
//! objects changed, other light, or only another view.
mod area;
mod show;
mod worker;

use crate::export::tracer::{Lighting, Snapshot, live_camera};
use crate::look::{
    SceneLook,
    watch::{Changes, Seen},
};
use crate::{EditModeState, OutboundUiMessages};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use pentimento_ipc::{
    BevyToUi, EditMode, RenderPageCommand, RenderPageState, RenderTool, TraceDevice, TracePhase,
    TraceProgress, TracedView,
};
use pentimento_renderer as render;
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
    progress: TraceProgress,
    stale: Stale,
    live: Option<Live>,
}

/// What the worker does not know yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Stale {
    objects: bool,
    light: bool,
}

/// The traced view while the page is open.
struct Live {
    worker: Worker,
    /// The scene must not be copied before.
    not_before: Instant,
    sent: Option<Shot>,
    /// When the camera left the view that is on the screen.
    outdated: Option<Instant>,
    /// View of the picture on the screen.
    shown: u64,
}

impl RenderPage {
    /// Whether a drag in the scene belongs to the tool instead of objects and handles.
    pub fn takes_drags(&self) -> bool {
        self.tool == RenderTool::Region
    }
}

pub(crate) struct RenderPagePlugin;

impl Plugin for RenderPagePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RenderPage>()
            .add_plugins(show::ShowPlugin)
            .add_systems(
                Update,
                (
                    area::drag_region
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
    match command {
        RenderPageCommand::GetState => {
            let mut page = world.resource_mut::<RenderPage>();
            (page.wanted, page.last) = (true, None);
        }
        RenderPageCommand::SetView(next) => {
            if let Err(message) = next.validate() {
                world.resource_mut::<RenderPage>().last = None;
                return tell(world, message);
            }
            let next = *next;
            let mut page = world.resource_mut::<RenderPage>();
            if page.view.paused != next.paused
                && let Some(live) = &page.live
            {
                live.worker.pause(next.paused);
            }
            page.view = next;
        }
        RenderPageCommand::SetTool(tool) => {
            let mut page = world.resource_mut::<RenderPage>();
            (page.tool, page.dragged) = (*tool, None);
            if let Some(mut look) = world.get_resource_mut::<SceneLook>() {
                look.picking_focus = *tool == RenderTool::Focus;
            }
        }
        RenderPageCommand::Restart => {
            let mut page = world.resource_mut::<RenderPage>();
            page.stale = Stale {
                objects: true,
                light: true,
            };
            if let Some(live) = &mut page.live {
                (live.sent, live.not_before) = (None, Instant::now());
            }
        }
    }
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
        (),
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
    mut page: ResMut<RenderPage>,
) {
    let altered = changes.collect(&mut next);
    #[cfg(feature = "mesh_painting")]
    let finished = !finishes.is_empty();
    #[cfg(not(feature = "mesh_painting"))]
    let finished = false;
    if altered.objects || finished || !seen.same_objects(&next) {
        page.stale.objects = true;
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
            show::hide(world);
        }
        return;
    }
    world.resource_scope(|world, mut page: Mut<RenderPage>| follow(world, &mut page));
}

fn follow(world: &mut World, page: &mut RenderPage) {
    if !page.view.traced {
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
        match Worker::start() {
            Ok(worker) => {
                page.live = Some(Live {
                    worker,
                    not_before: Instant::now(),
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
    let stale = page.stale;
    let Some(live) = &mut page.live else { return };
    if live.sent.is_none() {
        live.worker.pause(page.view.paused);
    }
    if stale.objects && live.worker.is_free() && Instant::now() >= live.not_before {
        let begun = Instant::now();
        let profile = world.resource::<SceneLook>().render;
        match Snapshot::with_profile(world, profile) {
            Ok(scene) => {
                live.worker.scene(scene);
                page.stale = Stale::default();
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
    let exposed = |s: &Shot| s.settings.exposure;
    let other_light = live.sent.as_ref().map(exposed) != Some(exposed(&shot));
    if (page.stale.light || other_light) && !page.stale.objects {
        match Lighting::capture(world) {
            Ok(light) => live.worker.light(light, shot.settings.clone()),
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
    if let Some(progress) = progress {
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
    };
    if page.last.as_ref() != Some(&now) {
        page.last = Some(now.clone());
        outbound.send(BevyToUi::RenderPageChanged(Box::new(now)));
    }
}

#[cfg(test)]
mod tests;
