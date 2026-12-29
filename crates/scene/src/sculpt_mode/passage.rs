//! Entering and leaving sculpt mode with an object that is too large for one frame.
//!
//! What takes long is done by a [`Job`], and the window goes on: the object shows its
//! surface as before until everything of the other side is there, which then replaces it
//! in a single frame. Small objects change sides at once; both ways run the same steps
//! and end in the same state.
//!
//! Whatever is asked for meanwhile waits here and follows in order. Pointer input does
//! not: a stroke belongs to what was under the pointer.

#[cfg(feature = "mesh_painting")]
use super::repaint::{Repaint, Wanted};
use super::{SculptEvent, SculptState, SculptSurface, SculptingData, brush, preview, session};
use crate::OutboundUiMessages;
use crate::background::Job;
use crate::edit_mode::EditModeState;
use crate::surface_cache::{copy_of, fingerprint, place_of};
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, EditMode, SculptCommand, SculptMeshInfo};
use sculpting::{ChunkId, ChunkedMesh, Displacement, SculptingPipeline};
use std::collections::VecDeque;
use std::sync::Arc;

/// Objects up to this many faces change sides while the editor waits.
const QUICK_FACES: usize = 20_000;

const OPENING: &str = "Opening the object";
const WRITING: &str = "Writing the object";

/// The change of sides in progress, if any.
#[derive(Resource)]
pub(crate) struct Passage {
    work: Option<Work>,
    /// What was asked for since it began, the oldest first.
    held: VecDeque<Asked>,
    /// For the event that enters sculpt mode.
    opened: Option<Opened>,
    /// For the event that leaves it.
    written: Option<Written>,
    pub(crate) quick_faces: usize,
    /// Work in the background ends only while a test does not hold this.
    #[cfg(test)]
    pub(crate) gate: Arc<std::sync::Mutex<()>>,
}

impl Default for Passage {
    fn default() -> Self {
        Self {
            work: None,
            held: VecDeque::new(),
            opened: None,
            written: None,
            quick_faces: QUICK_FACES,
            #[cfg(test)]
            gate: default(),
        }
    }
}

enum Work {
    Opening(Opening),
    Leaving { entity: Entity, job: Job<Written> },
}

struct Opening {
    entity: Entity,
    job: Job<Result<Opened, String>>,
    /// Where the contents were that it reads.
    place: [usize; 4],
    /// The modes that were active.
    began: (EditMode, bool),
    /// What the interfaces show.
    said: String,
}

/// Something that has to wait for its turn.
#[derive(Clone)]
pub(super) enum Asked {
    Event(SculptEvent),
    Command(SculptCommand),
    /// Resolve the shortcut against the mode in effect when it reaches the
    /// front of the queue, including after a large object opens or closes.
    Shortcut {
        code: KeyCode,
        shift: bool,
        cursor: Option<Vec2>,
    },
}

/// An object as it is sculpted, with everything that shows it first.
pub(super) struct Opened {
    entity: Entity,
    pub mesh: ChunkedMesh,
    pub pipeline: SculptingPipeline,
    pub published: Option<ChunkedMesh>,
    pub first: First,
}

/// Meshes of all chunks of a surface that is not shown yet.
#[derive(Default)]
pub(crate) struct First {
    pub meshes: Vec<(ChunkId, Mesh)>,
    /// The painted height that moves them, and what it was made from.
    pub displacement: Option<Arc<Displacement>>,
    #[cfg(feature = "mesh_painting")]
    pub moving: Option<super::height::Moving>,
}

/// A sculpted surface as the asset of its object.
pub(super) struct Written {
    /// The surface that was written.
    from: ChunkedMesh,
    /// `None` if the object shows it already.
    asset: Option<Mesh>,
    contents: u64,
    #[cfg(feature = "mesh_painting")]
    repaint: Option<Repaint>,
}

impl Written {
    fn new(
        from: ChunkedMesh,
        is_changed: bool,
        #[cfg(feature = "mesh_painting")] wanted: Option<Wanted>,
    ) -> Self {
        #[allow(unused_mut)]
        let mut asset = from.to_bevy_mesh();
        let contents = fingerprint(&asset);
        Self {
            #[cfg(feature = "mesh_painting")]
            repaint: wanted.and_then(|wanted| wanted.make(&mut asset, contents)),
            from,
            asset: is_changed.then_some(asset),
            contents,
        }
    }

    /// The asset of a surface and what identifies it, unless that is another one.
    pub fn of(self, mesh: &ChunkedMesh) -> Option<(Mesh, u64)> {
        let same = self.from.same_authoritative_state(mesh);
        self.asset
            .filter(|_| same)
            .map(|mesh| (mesh, self.contents))
    }
}

impl Passage {
    fn is_changing(&self) -> bool {
        self.work.is_some() || !self.held.is_empty()
    }
    /// The object that was read for the event that enters it.
    pub(super) fn take_opened(&mut self, entity: Entity) -> Option<Opened> {
        self.opened.take().filter(|opened| opened.entity == entity)
    }
    pub(super) fn take_written(&mut self) -> Option<Written> {
        self.written.take()
    }
}

/// Whether an object is being prepared for sculpting.
pub(crate) fn is_opening(world: &World) -> bool {
    let passage = world.get_resource::<Passage>();
    passage.is_some_and(|passage| matches!(passage.work, Some(Work::Opening(_))))
}

/// Whether sculpt mode is about to end.
pub(crate) fn is_leaving(world: &World) -> bool {
    let passage = world.get_resource::<Passage>();
    passage.is_some_and(|passage| matches!(passage.work, Some(Work::Leaving { .. })))
}

/// Whether commands that were sent earlier are still to be carried out.
pub(crate) fn is_changing(world: &World) -> bool {
    world
        .get_resource::<Passage>()
        .is_some_and(Passage::is_changing)
}

/// Forget what is in progress, because another scene takes the place of this one.
pub(crate) fn reset(world: &mut World) {
    if let Some(mut passage) = world.get_resource_mut::<Passage>() {
        passage.work = None;
        passage.held.clear();
        passage.opened = None;
        passage.written = None;
    }
}

/// What a title says after some time.
fn progress<T: Send + 'static>(job: &Job<T>) -> String {
    match job.seconds() as u32 {
        0 => format!("{}...", job.title),
        seconds => format!("{}... {seconds} s", job.title),
    }
}

/// Let something through if it is its turn. Otherwise it is kept, or has no meaning
/// between the two sides.
pub(super) fn admit(world: &mut World, asked: Asked) -> Option<Asked> {
    use SculptEvent as E;
    let Some(mut passage) = world
        .get_resource_mut::<Passage>()
        .filter(|passage| passage.is_changing())
    else {
        return Some(asked);
    };
    let opening = match &passage.work {
        Some(Work::Opening(opening)) => Some(opening.entity),
        _ => None,
    };
    if let Asked::Event(event) = &asked {
        match event {
            // Neither side begins a stroke with these now.
            E::NativeFrameBegin { .. }
            | E::NativePointerPress { .. }
            | E::NativePointerMove { .. }
            | E::NativePointerRelease
            | E::NativeFrameEnd { .. } => return Some(asked),
            E::KeyboardAdjustStart { .. } | E::KeyboardAdjustConfirm => return None,
            E::Exit | E::KeyboardToggle { .. } | E::KeyboardCancel if opening.is_some() => {
                cancel(world);
                return None;
            }
            E::KeyboardCancel => return None,
            E::Exit if passage.held.is_empty() => return None,
            E::Enter { entity } if opening == Some(*entity) => return None,
            _ => {}
        }
    }
    passage.held.push_back(asked);
    None
}

/// Keep a command for the session that is about to open or to end.
pub(super) fn holds(world: &mut World, command: &SculptCommand) -> bool {
    is_changing(world) && admit(world, Asked::Command(command.clone())).is_none()
}

/// Stay on this side after all.
pub(crate) fn cancel(world: &mut World) {
    reset(world);
    let mode = crate::edit_mode::current(world);
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::SculptMeshChanged { mesh: None });
        outbound.send(BevyToUi::EditModeChanged { mode });
    }
}

/// Look after the work in progress. Returns the event that completes it, and then what
/// was asked for since.
pub(super) fn advance(world: &mut World) -> (Option<SculptEvent>, VecDeque<Asked>) {
    let Some(mut passage) = world.get_resource_mut::<Passage>() else {
        return default();
    };
    let completed = match passage.work.take() {
        None => None,
        Some(Work::Opening(opening)) => go_on_opening(world, opening),
        Some(Work::Leaving { entity, job }) => go_on_leaving(world, entity, job),
    };
    // A mode chosen meanwhile comes first: the rest was meant for that one.
    let is_requested = crate::edit_mode::is_requested(world);
    let mut passage = world.resource_mut::<Passage>();
    let held = match passage.work.is_some() || is_requested {
        true => VecDeque::new(),
        false => std::mem::take(&mut passage.held),
    };
    (completed, held)
}

/// Begin the long way for an event that enters or leaves sculpt mode with a large
/// object. `false` if the event can be carried out at once.
pub(super) fn begin(world: &mut World, event: &SculptEvent) -> bool {
    if let SculptEvent::Enter { entity }
    | SculptEvent::KeyboardToggle {
        entity: Some(entity),
    } = event
        && !world.resource::<SculptState>().active
    {
        if world.get::<crate::animation::Animation>(*entity).is_some() {
            session::refuse_target(world, crate::animation::DETACH.into());
            return true;
        }
        if crate::editable::protected(world, *entity) {
            session::refuse_target(world, crate::editable::PROTECTED.into());
            return true;
        }
    }
    if !world.contains_resource::<Passage>() {
        return false;
    }
    let active = world.resource::<SculptState>().active;
    match event {
        SculptEvent::Exit | SculptEvent::KeyboardToggle { .. } if active => leave(world),
        SculptEvent::Enter { entity }
        | SculptEvent::KeyboardToggle {
            entity: Some(entity),
        } if !active => open(world, *entity).is_some(),
        _ => false,
    }
}

fn modes(world: &World) -> (EditMode, bool) {
    let paint = world.get_resource::<crate::PaintMode>();
    (
        world.resource::<EditModeState>().mode,
        paint.is_some_and(|paint| paint.active),
    )
}

fn place(world: &World, entity: Entity) -> Option<[usize; 4]> {
    let handle = world.get::<Mesh3d>(entity)?;
    let meshes = world.resource::<Assets<Mesh>>();
    meshes.get(&handle.0).map(place_of)
}

/// Read a large object in the background. `None` if it is small, or if something is
/// wrong with it that the short way will say.
fn open(world: &mut World, entity: Entity) -> Option<()> {
    let handle = world.get::<Mesh3d>(entity)?;
    let asset = world.resource::<Assets<Mesh>>().get(&handle.0)?;
    let vertices = asset.count_vertices();
    let faces = asset.indices().map_or(vertices, |indices| indices.len()) / 3;
    let affine = world.get::<GlobalTransform>(entity)?.affine();
    let is_flat = !affine.is_finite() || affine.matrix3.determinant().abs() < 1e-10;
    if faces <= world.resource::<Passage>().quick_faces
        || is_flat
        || crate::brush_presets::active(world)
    {
        return None;
    }
    let place = place_of(asset);
    let saved = world.get::<SculptSurface>(entity);
    let published = saved.and_then(|saved| saved.current(asset)).cloned();
    let copy = published.is_none().then(|| copy_of(asset));
    #[cfg(feature = "mesh_painting")]
    let moving = super::height::moving(world, entity);
    let preset = brush::configured_sculpt_preset(world.resource::<SculptState>());
    #[cfg(test)]
    let gate = world.resource::<Passage>().gate.clone();
    let job: Job<Result<Opened, String>> = Job::start(OPENING, move || {
        #[cfg(test)]
        let _turn = gate.lock();
        let mut mesh = match (&published, copy) {
            (Some(mesh), _) => mesh.clone(),
            (None, Some(copy)) => session::read(&copy)?,
            (None, None) => unreachable!("one of them is there"),
        };
        let mut pipeline = SculptingPipeline::new(preset);
        pipeline.start_history(entity.index().index(), &mut mesh, None);
        #[allow(unused_mut)]
        let mut first = First::default();
        #[cfg(feature = "mesh_painting")]
        if let Some((map, amount)) = moving {
            first.displacement = Some(Arc::new(Displacement::new(map.clone(), amount)));
            first.moving = Some((map, amount));
        }
        first.meshes = mesh.take_changed_meshes_moved(first.displacement.as_deref());
        Ok(Opened {
            entity,
            mesh,
            pipeline,
            published,
            first,
        })
    });
    let began = modes(world);
    let mut opening = Opening {
        entity,
        job,
        place,
        began,
        said: String::new(),
    };
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::EditModeChanged {
            mode: EditMode::Sculpt,
        });
    }
    tell_opening(world, &mut opening, (faces, vertices));
    world.resource_mut::<Passage>().work = Some(Work::Opening(opening));
    Some(())
}

/// Say how long the opening object has taken already.
fn tell_opening(world: &mut World, opening: &mut Opening, (faces, vertices): (usize, usize)) {
    let said = format!("{} Esc to cancel.", progress(&opening.job));
    if opening.said == said {
        return;
    }
    opening.said.clone_from(&said);
    let name = world.get::<Name>(opening.entity);
    let mesh = Some(SculptMeshInfo {
        name: name.map(|name| name.to_string()),
        faces,
        vertices,
        busy: Some(said),
        ..default()
    });
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::SculptMeshChanged { mesh });
    }
}

fn go_on_opening(world: &mut World, mut opening: Opening) -> Option<SculptEvent> {
    let entity = opening.entity;
    let place = place(world, entity);
    // The object is gone, or another mode began.
    if place.is_none() || modes(world) != opening.began {
        cancel(world);
        return None;
    }
    let result = match opening.job.poll() {
        Ok(None) => {
            let handle = &world.get::<Mesh3d>(entity)?.0;
            let asset = world.resource::<Assets<Mesh>>().get(handle)?;
            let vertices = asset.count_vertices();
            let faces = asset.indices().map_or(vertices, |indices| indices.len()) / 3;
            let size = (faces, vertices);
            tell_opening(world, &mut opening, size);
            world.resource_mut::<Passage>().work = Some(Work::Opening(opening));
            return None;
        }
        Ok(Some(result)) => result,
        Err(stopped) => Err(stopped.to_string()),
    };
    if place != Some(opening.place) && open(world, entity).is_some() {
        // It was changed meanwhile, so it is read again.
        return None;
    }
    match result {
        Ok(opened) => {
            let is_same = place == Some(opening.place);
            world.resource_mut::<Passage>().opened = is_same.then_some(opened);
            Some(SculptEvent::Enter { entity })
        }
        Err(message) => {
            cancel(world);
            session::refuse_target(world, message);
            None
        }
    }
}

/// Write a large surface to the asset of its object in the background. `false` if there
/// is little to do.
fn leave(world: &mut World) -> bool {
    let Some(entity) = world.resource::<SculptState>().target_entity else {
        return false;
    };
    let most = world.resource::<Passage>().quick_faces;
    let mesh = world.resource::<SculptingData>().chunked_mesh.as_ref();
    if mesh.is_none_or(|mesh| mesh.total_face_count() <= most) {
        return false;
    }
    session::finish_last_stroke(world);
    let data = world.resource::<SculptingData>();
    let Some(mesh) = data.chunked_mesh.clone() else {
        return false;
    };
    let published = data.published.as_ref();
    let is_changed = published.is_none_or(|known| !known.same_authoritative_state(&mesh));
    #[cfg(feature = "mesh_painting")]
    let wanted = Wanted::read(world, entity, is_changed);
    #[cfg(feature = "mesh_painting")]
    let is_nothing = !is_changed && wanted.is_none();
    #[cfg(not(feature = "mesh_painting"))]
    let is_nothing = !is_changed;
    if is_nothing {
        return false;
    }
    #[cfg(test)]
    let gate = world.resource::<Passage>().gate.clone();
    let job = Job::start(WRITING, move || {
        #[cfg(test)]
        let _turn = gate.lock();
        Written::new(
            mesh,
            is_changed,
            #[cfg(feature = "mesh_painting")]
            wanted,
        )
    });
    preview::leave(world);
    let mut data = world.resource_mut::<SculptingData>();
    // Its result would come too late.
    data.running = None;
    data.busy = Some(progress(&job));
    world.resource_mut::<Passage>().work = Some(Work::Leaving { entity, job });
    true
}

fn go_on_leaving(world: &mut World, entity: Entity, job: Job<Written>) -> Option<SculptEvent> {
    let written = match job.poll() {
        Ok(None) => {
            let said = progress(&job);
            let mut data = world.resource_mut::<SculptingData>();
            if data.busy.as_ref() != Some(&said) {
                data.busy = Some(said);
            }
            world.resource_mut::<Passage>().work = Some(Work::Leaving { entity, job });
            return None;
        }
        Ok(Some(written)) => Some(written),
        // The short way does it again and will tell what is wrong.
        Err(_) => None,
    };
    #[cfg(feature = "mesh_painting")]
    let written = written.map(|mut written| {
        if let Some(repaint) = &mut written.repaint {
            repaint.compare(world, entity);
        }
        written
    });
    world.resource_mut::<Passage>().written = written;
    Some(SculptEvent::Exit)
}

/// Carry out the event that completes a passage.
pub(super) fn complete(world: &mut World, event: SculptEvent) {
    #[cfg(feature = "mesh_painting")]
    let repaint = {
        let target = world.resource::<SculptState>().target_entity;
        let mut passage = world.resource_mut::<Passage>();
        let written = passage.written.as_mut();
        target.zip(written.and_then(|written| written.repaint.take()))
    };
    world
        .run_system_cached_with(session::apply_sculpt_event, event)
        .expect("Sculpt event owner resources available");
    #[cfg(feature = "mesh_painting")]
    if let Some((target, repaint)) = repaint {
        repaint.show(world, target);
    }
    let mut passage = world.resource_mut::<Passage>();
    // Whatever was not taken belongs to nobody.
    passage.opened = None;
    passage.written = None;
}
