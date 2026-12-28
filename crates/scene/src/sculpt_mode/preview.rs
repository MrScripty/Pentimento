//! Trying a rebuild of the object. The new faces are shown in place of the surface and
//! follow every change of the settings and guides, but the object stays as it is until
//! they are applied.
//!
//! A native thread or a browser frame prepares the original once. Settings
//! that arrive while it works replace those that wait, so nothing is queued. For each it
//! first makes a rough result and then, if nothing newer came, the one that is applied.
//! Every result is made from the original, never from another result.

use super::display::SculptChunkDisplay;
use super::guides::GuideSession;
use super::operations;
use super::{SculptState, SculptingData, outcome};
use crate::OutboundUiMessages;
use bevy::picking::prelude::Pickable;
use bevy::prelude::*;
use pentimento_ipc::{
    BevyToUi, SculptPreviewCommand, SculptPreviewInfo, SculptPreviewStage, SculptRebuild,
};
use sculpting::{Cancel, ChunkedMesh, GuideCurve, OperationError, Planner, Rebuild, Rebuilt};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};

/// Most faces of a rough result, which has to follow the hand. Larger ones than wanted
/// already show where the edges go and where faces get smaller.
const ROUGH_FACES: usize = 6_000;

/// Settings to work with.
struct Ask {
    number: u64,
    rebuild: Rebuild,
    /// Stops the better result when something newer is asked for.
    rest: Cancel,
}

/// A result with the meshes that show it, each with whether it has four-sided faces.
type Shown = (Arc<Rebuilt>, Vec<(Mesh, bool)>);

struct Answer {
    number: u64,
    /// What applying makes, not a rough version of it.
    finished: bool,
    made: Result<Shown, OperationError>,
}

enum News {
    Prepared,
    Answer(Answer),
}

/// Work for one preview. It ends when this is dropped.
struct Worker {
    asks: Sender<Ask>,
    news: Mutex<Receiver<News>>,
    #[cfg(target_arch = "wasm32")]
    local: Box<Mutex<FrameWorker>>,
    all: Cancel,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.all.cancel();
    }
}

impl Worker {
    fn new(mesh: ChunkedMesh) -> std::io::Result<Self> {
        let (asks, asked) = channel();
        let (sender, news) = channel();
        let all = Cancel::default();
        #[cfg(target_arch = "wasm32")]
        let local = Box::new(Mutex::new(FrameWorker::new(mesh, asked, sender, &all)));
        #[cfg(not(target_arch = "wasm32"))]
        let own = all.clone();
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::Builder::new()
            .name("sculpt preview".into())
            .spawn(move || work(mesh, &asked, &sender, &own))?;
        Ok(Self {
            asks,
            news: Mutex::new(news),
            #[cfg(target_arch = "wasm32")]
            local,
            all,
        })
    }
}

/// One stage of one request. Both hosts call the same planner and publish
/// the same meshes. A missing draft just means the final answer comes next.
fn evaluate(
    planner: &mut Result<Planner, OperationError>,
    ask: &Ask,
    finished: bool,
    all: &Cancel,
) -> Option<Answer> {
    let made = match planner {
        Err(error) if finished => Err(error.clone()),
        Err(_) => return None,
        Ok(planner) if finished => planner.finished(&ask.rebuild, &ask.rest),
        Ok(planner) => Ok(planner.draft(&ask.rebuild, ROUGH_FACES, all).ok()??),
    };
    if all.is_cancelled() || (finished && ask.rest.is_cancelled()) {
        return None;
    }
    let made = made.map(|made| {
        // The result itself has to count as changed when it is applied.
        let mut mesh = made.mesh.clone();
        let meshes = mesh
            .take_changed_meshes()
            .into_iter()
            .map(|(id, part)| (part, mesh.chunks[&id].mesh.has_quads()))
            .collect();
        (Arc::new(made), meshes)
    });
    Some(Answer {
        number: ask.number,
        finished,
        made,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn work(mesh: ChunkedMesh, asked: &Receiver<Ask>, news: &Sender<News>, all: &Cancel) {
    let mut planner = Planner::new(&mesh, all);
    drop(mesh);
    let _ = news.send(News::Prepared);
    while let Ok(mut ask) = asked.recv() {
        while let Ok(newer) = asked.try_recv() {
            ask = newer;
        }
        for finished in [false, true] {
            if all.is_cancelled() {
                return;
            }
            if let Some(answer) = evaluate(&mut planner, &ask, finished, all)
                && news.send(News::Answer(answer)).is_err()
            {
                return;
            }
        }
    }
}

/// A single-threaded browser cannot block waiting for the next input. Work
/// on one stage per frame so a guide or setting can replace a pending result.
#[cfg(any(test, target_arch = "wasm32"))]
struct FrameWorker {
    planner: Result<Planner, OperationError>,
    asked: Receiver<Ask>,
    news: Sender<News>,
    refine: Option<Ask>,
}
#[cfg(any(test, target_arch = "wasm32"))]
impl FrameWorker {
    fn new(mesh: ChunkedMesh, asked: Receiver<Ask>, news: Sender<News>, all: &Cancel) -> Self {
        let planner = Planner::new(&mesh, all);
        let _ = news.send(News::Prepared);
        Self {
            planner,
            asked,
            news,
            refine: None,
        }
    }
    fn advance(&mut self, all: &Cancel) {
        if all.is_cancelled() {
            return;
        }
        let newest = self.asked.try_iter().last();
        let finished = newest.is_none();
        let Some(ask) = newest.or_else(|| self.refine.take()) else {
            return;
        };
        if let Some(answer) = evaluate(&mut self.planner, &ask, finished, all) {
            let _ = self.news.send(News::Answer(answer));
        }
        if !finished {
            self.refine = Some(ask);
        }
    }
}

/// A rebuild that is being tried on the object.
pub(crate) struct Preview {
    worker: Worker,
    /// What all results are made from.
    original: ChunkedMesh,
    rebuild: SculptRebuild,
    /// The object that a result is shown instead of, and the guides that were used.
    object: outcome::State,
    guides: Vec<GuideCurve>,
    /// Revision of the guides that were looked at last.
    seen: u64,
    /// Number and stop of the latest settings.
    asked: (u64, Cancel),
    prepared: bool,
    shown: Vec<Entity>,
    /// The result for the latest settings, once it is finished.
    result: Option<Arc<Rebuilt>>,
    text: Option<String>,
    /// Replaces the last rebuild, which started from the same object.
    again: bool,
    applying: bool,
    /// There is no result for the latest settings.
    failed: bool,
    /// Counts what is reported.
    revision: u64,
}

/// The object before the last rebuild that was tried, while nothing else changed it.
pub(crate) struct Before {
    pub mesh: ChunkedMesh,
    /// Whether that was a reduction. Reducing the quads of a remesh starts from those.
    pub reduces: bool,
    /// The object after it.
    pub after: outcome::State,
}

impl Drop for Preview {
    /// Nobody waits for the better result either.
    fn drop(&mut self) {
        self.asked.1.cancel();
    }
}

impl Preview {
    pub fn info(&self) -> SculptPreviewInfo {
        let stage = match &self.result {
            _ if self.applying => SculptPreviewStage::Applying,
            Some(_) => SculptPreviewStage::Ready,
            None if !self.prepared => SculptPreviewStage::Preparing,
            None => SculptPreviewStage::Refining,
        };
        SculptPreviewInfo {
            reduces: matches!(self.rebuild, SculptRebuild::Reduce { .. }),
            stage,
            text: self.text.clone(),
            again: self.again,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// Tell the user why something did not happen.
fn tell(world: &mut World, message: &str) {
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::Error {
            code: "sculpt_preview".into(),
            message: message.into(),
        });
    }
}

/// Apply a command about a preview.
pub(super) fn apply_preview_command(world: &mut World, command: SculptPreviewCommand) {
    let active = world
        .get_resource::<SculptState>()
        .is_some_and(|state| state.active);
    if !active {
        return tell(world, "Enter sculpt mode to preview a remesh.");
    }
    match command {
        SculptPreviewCommand::Show { rebuild } => show(world, rebuild),
        SculptPreviewCommand::Apply => {
            let mut data = world.resource_mut::<SculptingData>();
            match &mut data.preview {
                Some(preview) => {
                    preview.applying = true;
                    preview.revision += 1;
                }
                None => tell(world, "There is no preview to apply."),
            }
        }
        SculptPreviewCommand::Cancel => close(world),
    }
}

fn show(world: &mut World, rebuild: SculptRebuild) {
    let data = world.resource_mut::<SculptingData>().into_inner();
    let (Some(pipeline), Some(mesh)) = (&data.pipeline, &data.chunked_mesh) else {
        return;
    };
    if let Some(title) = data.busy() {
        let message = format!("Wait for the running operation: {title}.");
        return tell(world, &message);
    }
    if pipeline.is_stroke_active() {
        return tell(world, "Finish the stroke before previewing a remesh.");
    }
    if operations::rebuild(rebuild, Vec::new()).is_none() {
        return tell(world, "The settings for the preview are invalid.");
    }
    if let Some(preview) = &mut data.preview {
        // What is being applied does not change any more.
        if !preview.applying {
            preview.rebuild = rebuild;
            preview.ask(&data.guides);
        }
        return;
    }
    let object = outcome::state(pipeline, mesh);
    let reduces = matches!(rebuild, SculptRebuild::Reduce { .. });
    let undoable = pipeline.history_status().undo_strokes > 0;
    let before = data
        .before
        .as_ref()
        .filter(|before| undoable && before.after == object && before.reduces == reduces);
    let original = before.map_or(mesh, |before| &before.mesh).clone();
    let again = before.is_some();
    match Worker::new(original.clone()) {
        Ok(worker) => {
            let mut preview = Preview {
                worker,
                original,
                rebuild,
                object,
                guides: Vec::new(),
                seen: 0,
                asked: (0, Cancel::default()),
                prepared: false,
                shown: Vec::new(),
                result: None,
                text: None,
                again,
                applying: false,
                failed: false,
                revision: data.preview_revision,
            };
            preview.ask(&data.guides);
            data.preview = Some(preview);
        }
        Err(error) => tell(world, &format!("Cannot start the preview: {error}.")),
    }
}

impl Preview {
    /// Work with the latest settings and guides.
    fn ask(&mut self, guides: &GuideSession) {
        self.guides = self.curves(guides);
        let (number, rest) = &mut self.asked;
        rest.cancel();
        *number += 1;
        *rest = Cancel::default();
        self.seen = guides.revision();
        self.result = None;
        self.failed = false;
        self.revision += 1;
        if let Some(rebuild) = operations::rebuild(self.rebuild, self.guides.clone()) {
            let (number, rest) = (*number, rest.clone());
            // The receiver lives as long as this preview does.
            let _ = self.worker.asks.send(Ask {
                number,
                rebuild,
                rest,
            });
        }
    }

    /// The lines that count for this rebuild, with the one that is being drawn.
    fn curves(&self, guides: &GuideSession) -> Vec<GuideCurve> {
        match self.rebuild {
            SculptRebuild::Flow { settings } => guides.live_curves(settings.reach.clamp(0.0, 50.0)),
            SculptRebuild::Reduce { .. } => Vec::new(),
        }
    }

    /// Take the shown result off the screen.
    fn clear(&mut self, commands: &mut Commands) {
        for entity in self.shown.drain(..) {
            commands.entity(entity).try_despawn();
        }
    }

    /// End the preview. The object was never changed.
    pub fn close(mut self, commands: &mut Commands) {
        self.clear(commands);
    }
}

/// End the preview, if there is one, and show the object again.
pub(super) fn close(world: &mut World) {
    let Some(mut data) = world.get_resource_mut::<SculptingData>() else {
        return;
    };
    let Some(preview) = data.preview.take() else {
        return;
    };
    end(world, preview);
}

/// What the user reads when sculpt mode ends with a preview.
pub(super) const NOT_APPLIED: &str = "The preview was not applied. The object is as it was before.";

/// End the preview because sculpt mode is about to end.
pub(super) fn leave(world: &mut World) {
    let data = world.get_resource::<SculptingData>();
    if data.is_some_and(|data| data.preview.is_some()) {
        close(world);
        tell(world, NOT_APPLIED);
    }
}

/// Colors of the shown result: neutral, so that nobody takes it for the painted object.
const FACES: Color = Color::srgb(0.55, 0.55, 0.57);

/// The material of shown results.
#[derive(Resource, Default)]
pub(crate) struct PreviewLook(Handle<StandardMaterial>);

/// Go after the guides, show what the thread made, and apply it if that is wanted.
pub(crate) fn follow(world: &mut World) {
    let mut taken = {
        let Some(mut data) = world.get_resource_mut::<SculptingData>() else {
            return;
        };
        let Some(preview) = data.bypass_change_detection().preview.take() else {
            return;
        };
        preview
    };
    let data = world.resource::<SculptingData>();
    let object = data.pipeline.as_ref().zip(data.chunked_mesh.as_ref());
    if object.map(|(pipeline, mesh)| outcome::state(pipeline, mesh)) != Some(taken.object) {
        // Something else changed the object. Its new shape has to be prepared first.
        end(world, taken);
        return;
    }
    if taken.seen != data.guides.revision() && !taken.applying {
        taken.seen = data.guides.revision();
        if taken.curves(&data.guides) != taken.guides {
            taken.ask(&data.guides);
        }
    }
    #[cfg(target_arch = "wasm32")]
    taken
        .worker
        .local
        .lock()
        .unwrap()
        .advance(&taken.worker.all);
    let mut answer = None;
    loop {
        let news = taken.worker.news.lock().unwrap().try_recv();
        match news {
            Ok(News::Prepared) => {
                taken.prepared = true;
                taken.revision += 1;
            }
            // Only the last one is worth showing.
            Ok(News::Answer(new)) => answer = Some(new),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                end(world, taken);
                return tell(
                    world,
                    "The preview stopped unexpectedly. The object is unchanged.",
                );
            }
        }
    }
    if let Some(answer) = answer {
        taken.receive(world, answer);
    }
    if !taken.applying {
        return put_back(world, taken);
    }
    match (&taken.result, taken.failed) {
        (Some(result), _) => {
            let result = Arc::clone(result);
            let text = taken.text.clone().unwrap_or_default();
            let reduces = taken.info().reduces;
            taken.applying = false;
            put_back(world, taken);
            operations::apply_tried(world, result, text, reduces);
        }
        (None, true) => {
            taken.applying = false;
            let text = taken.text.clone().unwrap_or_default();
            taken.revision += 1;
            put_back(world, taken);
            tell(world, &text);
        }
        (None, false) => put_back(world, taken),
    }
}

/// The object that the preview starts from.
pub(super) fn source(world: &World) -> Option<ChunkedMesh> {
    let preview = world.get_resource::<SculptingData>()?.preview.as_ref()?;
    Some(preview.original.clone())
}

/// Whether applying the preview replaces the last rebuild.
pub(super) fn is_again(world: &World) -> bool {
    let data = world.get_resource::<SculptingData>();
    let preview = data.and_then(|data| data.preview.as_ref());
    preview.is_some_and(|preview| preview.again)
}

fn put_back(world: &mut World, preview: Preview) {
    let mut data = world.resource_mut::<SculptingData>();
    data.bypass_change_detection().preview = Some(preview);
}

fn end(world: &mut World, preview: Preview) {
    let mut data = world.resource_mut::<SculptingData>();
    data.preview_revision = preview.revision + 1;
    let mut display = std::mem::take(&mut data.display);
    let mut commands = world.commands();
    display.cover(false, &mut commands);
    preview.close(&mut commands);
    world.flush();
    world.resource_mut::<SculptingData>().display = display;
}

impl Preview {
    /// Show a result. A rough one stays until the better one is there.
    fn receive(&mut self, world: &mut World, answer: Answer) {
        self.revision += 1;
        let latest = answer.number == self.asked.0;
        let (made, meshes) = match answer.made {
            Ok(made) => made,
            Err(error) => {
                if latest {
                    self.failed = true;
                    self.text = Some(format!("This cannot be made. {error}."));
                }
                return;
            }
        };
        if latest && answer.finished {
            let asked = operations::rebuild(self.rebuild, Vec::new());
            let faces = self.original.total_face_count();
            self.text = asked.map(|asked| outcome::describe(&made, &asked, faces));
            self.result = Some(made);
        }
        let Some(target) = world.resource::<SculptState>().target_entity else {
            return;
        };
        let material = look(world);
        let meshes: Vec<_> = {
            let Some(mut assets) = world.get_resource_mut::<Assets<Mesh>>() else {
                return;
            };
            let meshes = meshes.into_iter();
            meshes
                .map(|(mesh, quads)| (assets.add(mesh), quads))
                .collect()
        };
        for entity in self.shown.drain(..) {
            world.despawn(entity);
        }
        for (mesh, quads) in meshes {
            let mut entity = world.spawn((
                SculptChunkDisplay,
                ChildOf(target),
                Mesh3d(mesh),
                MeshMaterial3d(material.clone()),
                Pickable::IGNORE,
            ));
            outline(&mut entity, quads);
            self.shown.push(entity.id());
        }
        let mut data = world.resource_mut::<SculptingData>();
        let mut display = std::mem::take(&mut data.display);
        display.cover(true, &mut world.commands());
        world.flush();
        world.resource_mut::<SculptingData>().display = display;
    }
}

/// The material of shown results, made once.
fn look(world: &mut World) -> Handle<StandardMaterial> {
    if let Some(known) = world.get_resource::<PreviewLook>() {
        return known.0.clone();
    }
    let Some(mut materials) = world.get_resource_mut::<Assets<StandardMaterial>>() else {
        return Handle::default();
    };
    let look = materials.add(StandardMaterial {
        base_color: FACES,
        perceptual_roughness: 0.75,
        ..default()
    });
    world.insert_resource(PreviewLook(look.clone()));
    look
}

/// Draw the edges of the faces, whether or not the object shows its own.
fn outline(entity: &mut EntityWorldMut, quads: bool) {
    #[cfg(feature = "wireframe")]
    {
        use bevy::pbr::wireframe::{Wireframe, WireframeColor, WireframeTopology};
        entity.insert((
            Wireframe,
            WireframeColor {
                color: Color::srgb(0.06, 0.07, 0.09),
            },
        ));
        if quads {
            entity.insert(WireframeTopology::Quads);
        }
    }
    #[cfg(not(feature = "wireframe"))]
    let _ = (entity, quads);
}

#[cfg(test)]
#[test]
fn a_frame_can_replace_the_draft_without_applying_stale_settings() {
    use super::preview_tests::{preview_app, quads, single};
    let (app, _) = preview_app();
    let before = app
        .world()
        .resource::<SculptingData>()
        .chunked_mesh
        .clone()
        .unwrap();
    let cancel = Cancel::default();
    let (asks, asked) = channel();
    let (sender, news) = channel();
    let mut browser = FrameWorker::new(before.clone(), asked, sender, &cancel);
    assert!(matches!(news.try_recv(), Ok(News::Prepared)));
    let request = |number, faces| {
        asks.send(Ask {
            number,
            rebuild: operations::rebuild(quads(faces), Vec::new()).unwrap(),
            rest: Cancel::default(),
        })
        .unwrap();
    };
    request(1, 400);
    browser.advance(&cancel);
    request(2, 900);
    request(3, 500);
    browser.advance(&cancel);
    browser.advance(&cancel);
    let mut final_mesh = None;
    for report in news.try_iter() {
        let News::Answer(answer) = report else {
            panic!("prepared twice")
        };
        assert_ne!(answer.number, 2);
        if answer.finished {
            assert_eq!(answer.number, 3);
            assert!(final_mesh.is_none());
            final_mesh = Some(answer.made.unwrap().0);
        }
    }
    assert_eq!(
        final_mesh.unwrap().mesh.surface(),
        single(&before, quads(500), vec![]).surface()
    );
    request(4, 400);
    cancel.cancel();
    browser.advance(&cancel);
    assert!(news.try_recv().is_err());
}
