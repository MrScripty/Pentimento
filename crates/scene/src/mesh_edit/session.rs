//! One object being modeled: its polygons, the selection, the steps for undoing and
//! the preview of a running operation. Nothing here knows about the scene or input.
//!
//! Copies of a mesh share their memory, so a request gets copies of all that it looks
//! at. It is done at once if it reaches few elements, and on a thread of its own
//! otherwise.

use crate::background::Job;
use bevy::math::{Affine3A, DVec3, Vec3A};
use bevy::prelude::*;
use painting::poly_mesh::search::{self, Finder};
use painting::poly_mesh::tools::{
    self, Extrusion, MergeAt, Motion, bevel, bridge, connect, delete, dissolve, extrude_edges,
    extrude_faces, face_outside, fill, flip, inset, loop_cut, mark_hard, merge, shade, subdivide,
};
use painting::poly_mesh::{
    Element, Links, Marks, Patch, Patched, Picked, PolyMesh, Refusal, Selection, Topology, pick,
    select,
};
use pentimento_ipc::{ExtrudeAlong, ModelAction, ModelOperation};
use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

/// Memory that earlier states may always use. They get more while much is free.
const HISTORY_BYTES: u64 = 512 << 20;
/// Work on more elements than this goes to a thread of its own.
const MUCH: usize = 40_000;
/// Work whose reach is not known beforehand goes there on larger meshes.
pub(super) const LARGE: usize = 300_000;

/// The mesh at one moment. Copies share their memory.
#[derive(Clone)]
pub(super) struct Stage {
    pub mesh: PolyMesh,
    pub links: Arc<Links>,
    pub selection: Selection,
    /// Worked out once for all copies when somebody asks.
    selected: Arc<OnceLock<Selected>>,
    middle: Arc<OnceLock<Middle>>,
}

/// Selected elements of every kind. They stay the same while vertices move.
pub(super) struct Selected {
    pub vertices: Marks,
    pub edges: Marks,
    pub faces: Marks,
    pub counts: [usize; 3],
}

/// Place and direction of the selection in the space of the object.
struct Middle {
    center: Option<Vec3>,
    direction: Vec3,
}

impl Stage {
    #[cfg(test)]
    pub fn new(mesh: PolyMesh, kind: Element) -> Self {
        let links = Links::new(&mesh);
        Self::linked(mesh, links, kind)
    }
    pub fn linked(mesh: PolyMesh, links: Links, kind: Element) -> Self {
        let links = Arc::new(links);
        let selection = Selection::none(Topology::new(&mesh, &links), kind);
        Self::with(mesh, links, selection)
    }
    fn with(mesh: PolyMesh, links: Arc<Links>, selection: Selection) -> Self {
        Self {
            mesh,
            links,
            selection,
            selected: Arc::default(),
            middle: Arc::default(),
        }
    }
    /// The same mesh with nothing selected.
    pub fn without_selection(self, kind: Element) -> Self {
        let selection = Selection::none(self.topology(), kind);
        Self::with(self.mesh, self.links, selection)
    }
    pub fn topology(&self) -> Topology<'_> {
        Topology::new(&self.mesh, &self.links)
    }
    pub fn totals(&self) -> [usize; 3] {
        let edges = self.topology().edge_count();
        [self.mesh.vertex_count(), edges, self.mesh.face_count()]
    }
    pub fn selected(&self) -> &Selected {
        self.selected.get_or_init(|| {
            let topology = self.topology();
            let selection = &self.selection;
            let [vertices, edges, faces] = if self.is_all_selected() {
                [Element::Vertex, Element::Edge, Element::Face]
                    .map(|kind| Selection::all(topology, kind).marks().clone())
            } else {
                [
                    selection.vertices(topology),
                    selection.edges(topology),
                    selection.faces(topology),
                ]
            };
            Selected {
                counts: [vertices.count(), edges.count(), faces.count()],
                vertices,
                edges,
                faces,
            }
        })
    }
    fn middle(&self) -> &Middle {
        self.middle.get_or_init(|| {
            let selected = self.selected();
            let mut sum = DVec3::ZERO;
            for vertex in selected.vertices.iter() {
                sum += self.mesh.position(vertex).as_dvec3();
            }
            let count = selected.counts[0];
            let faces = selected.faces.iter();
            Middle {
                center: (count > 0).then(|| (sum / count as f64).as_vec3()),
                direction: faces.map(|face| self.mesh.area_normal(face)).sum(),
            }
        })
    }
    pub fn is_all_selected(&self) -> bool {
        let [vertices, edges, faces] = self.totals();
        self.selection.count()
            == match self.selection.kind() {
                Element::Vertex => vertices,
                Element::Edge => edges,
                Element::Face => faces,
            }
    }
    /// Work out everything about the selection.
    pub fn prepare(&self) {
        self.middle();
    }
    /// The same mesh and selection, known without looking at the elements.
    pub fn is_same(&self, other: &Self) -> bool {
        let same = Arc::ptr_eq(&self.selected, &other.selected);
        self.mesh.is_same_as(&other.mesh) && (same || self.selection == other.selection)
    }
    /// Memory that this stage does not share with another one.
    fn bytes_beside(&self, other: &Self) -> usize {
        self.mesh.bytes_beside(Some(&other.mesh))
            + self.links.bytes_beside(Some(&other.links))
            + match Arc::ptr_eq(&self.selected, &other.selected) {
                true => 0,
                // For each kind of element.
                false => 3 * self.selection.marks().bytes_beside(other.selection.marks()),
            }
    }
}

/// How the object lies in the scene. Users give lengths in units of the scene.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Space {
    pub world: Affine3A,
    pub inverse: Affine3A,
    pub rotation: Quat,
    /// Mean scale of the object.
    pub scale: f32,
}

impl Space {
    pub fn new(transform: &GlobalTransform) -> Self {
        let world = transform.affine();
        Self {
            world,
            inverse: world.inverse(),
            rotation: transform.to_scale_rotation_translation().1,
            scale: world.matrix3.determinant().abs().cbrt().max(1.0e-9),
        }
    }
}

/// What to do, and on which edge if the selection does not say it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Order {
    pub operation: ModelOperation,
    pub edge: u32,
}

/// A result that is shown but not applied.
struct Preview {
    order: Order,
    patched: Patched,
    stage: Stage,
}

/// The newest step while its numbers can still be changed.
struct Last {
    preview: Preview,
    base: Stage,
}

/// A change of the selection.
pub(super) enum Choice {
    All,
    Invert,
    Kind(Element),
    More,
    Less,
    Linked,
    /// Everything connected to an element, besides what is selected.
    LinkedTo(u32),
    Loops,
    /// Elements in a rectangle of the view.
    Box {
        view: pick::View,
        low: Vec2,
        high: Vec2,
        /// Whether what is selected stays, and whether the box releases instead.
        add: bool,
        remove: bool,
    },
}

enum Request {
    Preview(Order),
    Run(Order),
    Adjust(ModelOperation),
    Act(ModelAction),
    Choose(Choice),
}

/// What a request led to.
enum Outcome {
    Shown(Preview),
    Applied(Preview),
    Adjusted(Preview, Stage),
    Replaced(Stage),
    Chosen(Stage),
}

/// Everything a request looks at. It does not refer to the session, so it can go to
/// another thread.
struct Input {
    request: Request,
    now: Stage,
    space: Space,
    /// The mesh from which the numbers of the last operation started.
    base: Option<Stage>,
    shown: Option<Preview>,
    finder: Option<Finder>,
}

/// Why a request led to nothing, and the preview that it was to change.
struct Failed {
    refusal: Refusal,
    shown: Option<Box<Preview>>,
}

impl From<Refusal> for Failed {
    fn from(refusal: Refusal) -> Self {
        Self {
            refusal,
            shown: None,
        }
    }
}

struct Working {
    job: Job<Result<Outcome, Failed>>,
    is_preview: bool,
}

pub(super) struct Session {
    pub entity: Entity,
    pub space: Space,
    now: Stage,
    /// Earlier states, and what each adds to the memory of the next one.
    undo: VecDeque<(Stage, usize)>,
    redo: Vec<Stage>,
    preview: Option<Preview>,
    /// Shown while the preview is being changed elsewhere.
    viewed: Option<Stage>,
    last: Option<Last>,
    working: Option<Working>,
    /// The newest order for the preview, if it still has to be done.
    wanted: Option<Order>,
    /// The preview is applied as soon as it is up to date.
    applies: bool,
    /// The display still works on the state before, so further ones would only
    /// queue up.
    pub display_busy: bool,
    finder: Option<Finder>,
    searching: Option<Job<Finder>>,
    /// The mesh that the object has.
    given: PolyMesh,
    /// The object still has to get the current mesh.
    pub edited: bool,
}

impl Session {
    #[cfg(test)]
    pub fn new(entity: Entity, space: Space, mesh: PolyMesh, kind: Element) -> Self {
        let stage = Stage::new(mesh, kind);
        let finder = Finder::new(stage.topology());
        Self::open(entity, space, stage, finder)
    }
    pub fn open(entity: Entity, space: Space, now: Stage, finder: Finder) -> Self {
        Self {
            entity,
            space,
            given: now.mesh.clone(),
            now,
            undo: VecDeque::new(),
            redo: Vec::new(),
            preview: None,
            viewed: None,
            last: None,
            working: None,
            wanted: None,
            applies: false,
            display_busy: false,
            finder: Some(finder),
            searching: None,
            edited: false,
        }
    }

    /// The mesh without the running operation.
    pub fn now(&self) -> &Stage {
        &self.now
    }
    /// What the user sees.
    pub fn shown(&self) -> &Stage {
        let preview = self.preview.as_ref().map(|preview| &preview.stage);
        preview.or(self.viewed.as_ref()).unwrap_or(&self.now)
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn last(&self) -> Option<ModelOperation> {
        self.last.as_ref().map(|last| last.preview.order.operation)
    }
    /// A change is on its way that has to arrive or be cancelled before the next one.
    pub fn is_working(&self) -> bool {
        self.applies || self.working.as_ref().is_some_and(|w| !w.is_preview)
    }
    /// Nothing runs in the background, not even a preview.
    #[cfg(test)]
    pub fn is_settled(&self) -> bool {
        self.working.is_none() && self.wanted.is_none() && self.searching.is_none()
    }
    /// One line about work that takes long.
    pub fn progress(&self) -> Option<String> {
        let line = self.working.as_ref()?.job.describe()?;
        Some(match self.is_working() {
            true => format!("{line}. Esc to cancel."),
            false => line,
        })
    }
    /// Why something else has to wait.
    pub fn is_running(&self) -> String {
        let title = self.working.as_ref().map(|working| working.job.title);
        let title = title.unwrap_or("The last operation");
        format!("{title} is still running. Press Esc to cancel it first.")
    }
    /// An operation is shown or about to be.
    pub fn has_preview(&self) -> bool {
        self.preview.is_some() || self.working.is_some() || self.wanted.is_some()
    }

    /// Elements that a request looks at or makes, roughly.
    fn weight(&self, request: &Request) -> usize {
        let whole = self.now.mesh.face_slots();
        let selected = self.now.selection.count();
        // Unknown until it is done, but quick on a mesh of moderate size.
        let unknown = if whole > LARGE { whole } else { 0 };
        let operation = match request {
            Request::Preview(order) | Request::Run(order) => &order.operation,
            Request::Adjust(operation) => operation,
            Request::Act(action) => {
                return match action {
                    ModelAction::FlipNormals | ModelAction::FaceOutside => unknown.max(selected),
                    ModelAction::ShadeSmooth | ModelAction::ShadeFlat if selected == 0 => unknown,
                    _ => selected,
                };
            }
            Request::Choose(choice) => {
                return match choice {
                    Choice::Kind(_) | Choice::More | Choice::Less | Choice::Loops => selected,
                    _ => unknown,
                };
            }
        };
        let times = |n: u32| selected.saturating_mul(n as usize);
        match *operation {
            ModelOperation::Move { soft, .. }
            | ModelOperation::Rotate { soft, .. }
            | ModelOperation::Scale { soft, .. }
                if soft > 0.0 =>
            {
                unknown.max(selected)
            }
            ModelOperation::Subdivide { cuts } => times((cuts.min(100) + 1).pow(2)),
            ModelOperation::Bevel { segments, .. } => times(3 * segments.min(64)),
            // A loop around a square of this many faces.
            ModelOperation::LoopCut { cuts, .. } => whole.isqrt() * cuts.min(1000) as usize,
            _ => selected,
        }
    }

    /// Do something now if it is quick, or begin it.
    fn begin(&mut self, request: Request) -> Result<(), Refusal> {
        let is_preview = matches!(request, Request::Preview(_));
        let much = self.weight(&request) > MUCH;
        let finder = match request {
            Request::Choose(Choice::Box { .. }) => {
                self.finder(true);
                self.finder.clone()
            }
            _ => None,
        };
        let (base, shown) = match &request {
            Request::Preview(_) => {
                self.viewed = Some(self.shown().clone());
                (None, self.preview.take())
            }
            Request::Adjust(_) => {
                let last = self.last.as_ref();
                let shown = last.map(|last| Preview {
                    order: last.preview.order,
                    patched: last.preview.patched.clone(),
                    stage: last.preview.stage.clone(),
                });
                (last.map(|last| last.base.clone()), shown)
            }
            _ => (None, None),
        };
        let title = title(&request);
        let input = Input {
            request,
            now: self.now.clone(),
            space: self.space,
            base,
            shown,
            finder,
        };
        if much {
            let job = Job::start(title, move || {
                let outcome = input.perform()?;
                outcome.stage().prepare();
                Ok(outcome)
            });
            self.working = Some(Working { job, is_preview });
            return Ok(());
        }
        match input.perform() {
            Ok(outcome) => {
                self.install(outcome);
                Ok(())
            }
            Err(failed) => Err(self.fall_back(failed, is_preview)),
        }
    }

    /// Show again what was there before a request that failed.
    fn fall_back(&mut self, failed: Failed, is_preview: bool) -> Refusal {
        self.viewed = None;
        if is_preview {
            self.preview = failed.shown.map(|shown| *shown);
        }
        failed.refusal
    }

    fn install(&mut self, outcome: Outcome) {
        self.viewed = None;
        match outcome {
            Outcome::Shown(preview) => self.preview = Some(preview),
            Outcome::Applied(preview) => {
                self.preview = Some(preview);
                self.apply();
            }
            Outcome::Adjusted(preview, base) => {
                self.now = preview.stage.clone();
                // The step before keeps its place; only what it shares is different.
                if let Some((before, bytes)) = self.undo.back_mut() {
                    *bytes = before.bytes_beside(&self.now);
                }
                self.last = Some(Last { preview, base });
                self.edited = true;
            }
            Outcome::Replaced(stage) => self.replace(stage),
            Outcome::Chosen(stage) => self.choose_stage(stage),
        }
    }

    /// Take over what was finished in the background. Returns why something was not
    /// possible.
    pub fn poll(&mut self) -> Option<Refusal> {
        let mut problem = None;
        if let Some(working) = &self.working {
            let result = match working.job.poll() {
                Ok(None) => return None,
                Ok(Some(result)) => result,
                Err(stopped) => Err(Refusal(stopped.to_string().into()).into()),
            };
            let is_preview = working.is_preview;
            self.working = None;
            match result {
                Ok(outcome) => self.install(outcome),
                Err(failed) => problem = Some(self.fall_back(failed, is_preview)),
            }
        }
        if let Some(order) = self.wanted.take_if(|_| !self.display_busy) {
            let result = self.begin(Request::Preview(order));
            problem = result.err().or(problem);
        }
        if self.applies && self.wanted.is_none() && self.working.is_none() {
            self.apply();
        }
        problem
    }

    /// Change the selection. The numbers of the last operation belong to the old one.
    pub fn select(&mut self, selection: Selection) {
        if self.now.selection != selection {
            let (mesh, links) = (self.now.mesh.clone(), self.now.links.clone());
            self.choose_stage(Stage::with(mesh, links, selection));
        }
    }
    fn choose_stage(&mut self, stage: Stage) {
        if self.now.selection != stage.selection {
            self.now = stage;
            self.last = None;
        }
    }
    pub fn choose(&mut self, choice: Choice) -> Result<(), Refusal> {
        self.begin(Request::Choose(choice))
    }

    /// Show the result of an operation without applying it.
    pub fn preview(&mut self, order: Order) -> Result<(), Refusal> {
        let request = Request::Preview(order);
        if self.working.is_some() || (self.display_busy && self.weight(&request) > MUCH) {
            self.wanted = Some(order);
            return Ok(());
        }
        self.wanted = None;
        self.begin(request)
    }

    /// Take the preview away, and stop whatever is going on.
    pub fn cancel(&mut self) {
        self.preview = None;
        self.viewed = None;
        self.working = None;
        self.wanted = None;
        self.applies = false;
    }

    /// Make the preview the current mesh.
    pub fn apply(&mut self) {
        self.applies = self.working.is_some() || self.wanted.is_some();
        if self.applies {
            return;
        }
        let Some(preview) = self.preview.take() else {
            return;
        };
        let base = std::mem::replace(&mut self.now, preview.stage.clone());
        self.last = Some(Last {
            preview,
            base: base.clone(),
        });
        self.remember(base);
    }

    /// Run an operation at once.
    pub fn run(&mut self, order: Order) -> Result<(), Refusal> {
        self.cancel();
        self.begin(Request::Run(order))
    }

    /// Repeat the last operation with other numbers.
    pub fn adjust(&mut self, operation: ModelOperation) -> Result<(), Refusal> {
        let Some(last) = self.last.as_ref() else {
            return Err(Refusal(
                "The last operation can no longer be changed.".into(),
            ));
        };
        let same = std::mem::discriminant(&operation)
            == std::mem::discriminant(&last.preview.order.operation);
        if !same {
            return Err(Refusal(
                "The last operation was another one and stays as it is.".into(),
            ));
        }
        self.begin(Request::Adjust(operation))
    }

    pub fn act(&mut self, action: ModelAction) -> Result<(), Refusal> {
        self.cancel();
        self.begin(Request::Act(action))
    }

    /// Take over a mesh that was made elsewhere from the current one.
    pub fn accept(&mut self, mesh: PolyMesh, links: Arc<Links>, picked: &Picked) {
        self.cancel();
        let kind = self.now.selection.kind();
        let selection = Selection::from_picked(Topology::new(&mesh, &links), kind, picked);
        self.replace(Stage::with(mesh, links, selection));
    }

    fn replace(&mut self, next: Stage) {
        let base = std::mem::replace(&mut self.now, next);
        self.last = None;
        self.remember(base);
    }

    fn remember(&mut self, base: Stage) {
        self.edited = true;
        self.redo.clear();
        let bytes = base.bytes_beside(&self.now);
        self.undo.push_back((base, bytes));
        let free = painting::memory::available().unwrap_or(0) / 4;
        let most = HISTORY_BYTES.max(free) as usize;
        let mut total: usize = self.undo.iter().map(|(_, bytes)| bytes).sum();
        while total > most && self.undo.len() > 1 {
            let oldest = self.undo.pop_front();
            total -= oldest.map_or(0, |(_, bytes)| bytes);
        }
    }

    pub fn undo(&mut self) -> bool {
        self.cancel();
        let Some((before, _)) = self.undo.pop_back() else {
            return false;
        };
        let after = std::mem::replace(&mut self.now, before);
        self.redo.push(after);
        self.stepped();
        true
    }

    pub fn redo(&mut self) -> bool {
        self.cancel();
        let Some(after) = self.redo.pop() else {
            return false;
        };
        let before = std::mem::replace(&mut self.now, after);
        let bytes = before.bytes_beside(&self.now);
        self.undo.push_back((before, bytes));
        self.stepped();
        true
    }

    fn stepped(&mut self) {
        self.last = None;
        self.edited = true;
    }

    /// The search structure for the current mesh. A large one is brought up to date in
    /// the background; `None` until then, unless the caller can wait.
    pub fn finder(&mut self, wait: bool) -> Option<&mut Finder> {
        if let Some(job) = self.searching.take() {
            let found = match wait {
                true => job.wait().map(Some),
                false => job.poll(),
            };
            match found {
                Ok(None) => {
                    self.searching = Some(job);
                    return None;
                }
                Ok(found) => self.finder = found,
                // It is made anew below.
                Err(_) => {}
            }
        }
        let stage = &self.now;
        let apart = |finder: &Finder| stage.mesh.pages_apart(finder.topology().mesh);
        let is_quick = stage.mesh.face_slots() <= LARGE
            || self
                .finder
                .as_ref()
                .is_some_and(|finder| apart(finder) < 100);
        if !is_quick && !wait {
            let (stage, finder) = (stage.clone(), self.finder.take());
            self.searching = Some(Job::start("Searching", move || follow(finder, &stage)));
            return None;
        }
        let finder = self.finder.take();
        Some(self.finder.insert(follow(finder, &self.now)))
    }

    /// An order of the faces that somebody worked out already.
    pub fn order(&self) -> Option<Arc<search::Order>> {
        self.finder.as_ref().map(|finder| finder.order().clone())
    }

    pub fn stage_and_finder(&mut self) -> Option<(&Stage, &Finder)> {
        self.finder(false)?;
        Some((&self.now, self.finder.as_ref()?))
    }
    /// Seconds since the running work began.
    pub fn waited(&self) -> f32 {
        let working = self.working.as_ref().map(|working| working.job.seconds());
        let searching = self.searching.as_ref().map(Job::seconds);
        working.or(searching).unwrap_or(0.0)
    }

    /// The mesh as it was given to the object. If its texture was laid out again,
    /// earlier steps no longer fit to it.
    pub fn published(&mut self, mesh: PolyMesh, laid_out: bool) {
        self.edited = false;
        self.given = mesh.clone();
        if self.now.mesh != mesh {
            self.now.mesh = mesh;
            self.last = None;
        }
        if laid_out {
            self.undo.clear();
            self.redo.clear();
        }
    }

    /// The mesh that the object had when it was opened or last written.
    pub fn given(&self) -> &PolyMesh {
        &self.given
    }

    /// Earlier steps, for going on after the object was left.
    pub fn into_history(self) -> History {
        History {
            now: self.now,
            finder: self.finder,
            undo: self.undo,
            redo: self.redo,
        }
    }

    /// Go on with the steps of an earlier session if the mesh is still the same.
    pub fn resume(&mut self, history: History) {
        if history.now.mesh == self.now.mesh {
            self.undo = history.undo;
            self.redo = history.redo;
        }
    }
}

/// Steps of an object that is not being modeled now.
#[derive(Component)]
pub(super) struct History {
    now: Stage,
    finder: Option<Finder>,
    undo: VecDeque<(Stage, usize)>,
    redo: Vec<Stage>,
}

impl History {
    /// Everything known about the object, if it still has the same mesh.
    pub fn last_of(&self, mesh: &PolyMesh) -> Option<(Stage, Option<Finder>)> {
        let is_same = self.now.mesh.is_same_as(mesh);
        is_same.then(|| (self.now.clone(), self.finder.clone()))
    }
}

/// Bring a search structure up to date, or make the first one.
pub(super) fn follow(finder: Option<Finder>, stage: &Stage) -> Finder {
    match finder {
        Some(mut finder) => {
            finder.follow(stage.topology());
            finder
        }
        None => Finder::new(stage.topology()),
    }
}

impl Outcome {
    fn stage(&self) -> &Stage {
        match self {
            Self::Shown(preview) | Self::Applied(preview) | Self::Adjusted(preview, _) => {
                &preview.stage
            }
            Self::Replaced(stage) | Self::Chosen(stage) => stage,
        }
    }
}

/// What the user reads while it runs.
fn title(request: &Request) -> &'static str {
    let operation = match request {
        Request::Preview(order) | Request::Run(order) => &order.operation,
        Request::Adjust(operation) => operation,
        Request::Act(action) => {
            return match action {
                ModelAction::MergeAtCenter
                | ModelAction::MergeAtFirst
                | ModelAction::MergeAtLast
                | ModelAction::Collapse => "Merging",
                ModelAction::DeleteVertices
                | ModelAction::DeleteEdges
                | ModelAction::DeleteFaces => "Deleting",
                ModelAction::DissolveVertices
                | ModelAction::DissolveEdges
                | ModelAction::DissolveFaces => "Dissolving",
                ModelAction::Connect => "Connecting",
                ModelAction::Fill => "Filling",
                ModelAction::FlipNormals | ModelAction::FaceOutside => "Turning faces",
                ModelAction::ShadeSmooth
                | ModelAction::ShadeFlat
                | ModelAction::MarkHard
                | ModelAction::ClearHard => "Changing the shading",
            };
        }
        Request::Choose(_) => return "Selecting",
    };
    match operation {
        ModelOperation::Move { .. } => "Moving",
        ModelOperation::Rotate { .. } => "Rotating",
        ModelOperation::Scale { .. } => "Scaling",
        ModelOperation::Extrude { .. } | ModelOperation::ExtrudeEdges { .. } => "Extruding",
        ModelOperation::Inset { .. } => "Insetting",
        ModelOperation::Bevel { .. } => "Bevelling",
        ModelOperation::LoopCut { .. } => "Cutting",
        ModelOperation::Subdivide { .. } => "Subdividing",
        ModelOperation::MergeByDistance { .. } => "Merging",
        ModelOperation::Bridge { .. } => "Bridging",
    }
}

impl Input {
    fn perform(self) -> Result<Outcome, Failed> {
        let now = self.now;
        Ok(match self.request {
            Request::Preview(order) => Outcome::Shown(make(&now, &self.space, order, self.shown)?),
            Request::Run(order) => Outcome::Applied(make(&now, &self.space, order, None)?),
            Request::Adjust(operation) => {
                let (base, shown) = self.base.zip(self.shown).expect("a step to change");
                let order = Order {
                    operation,
                    ..shown.order
                };
                let preview = make(&base, &self.space, order, Some(shown))?;
                Outcome::Adjusted(preview, base)
            }
            Request::Act(action) => {
                let patch = act(&now, action)?;
                let done = Patched::new(&now.mesh, &now.links, patch)?;
                let kind = now.selection.kind();
                let selection = Selection::from_picked(done.topology(), kind, &done.picked);
                Outcome::Replaced(Stage::with(done.mesh, done.links, selection))
            }
            Request::Choose(choice) => {
                let selection = chosen(&now, choice, self.finder.as_ref())?;
                Outcome::Chosen(Stage::with(now.mesh, now.links, selection))
            }
        })
    }
}

pub(super) fn act(stage: &Stage, action: ModelAction) -> Result<Patch, Refusal> {
    let topology = stage.topology();
    let selection = &stage.selection;
    match action {
        ModelAction::MergeAtCenter => merge(topology, selection, MergeAt::Center),
        ModelAction::MergeAtFirst => merge(topology, selection, MergeAt::First),
        ModelAction::MergeAtLast => merge(topology, selection, MergeAt::Last),
        ModelAction::Collapse => merge(topology, selection, MergeAt::Collapse),
        ModelAction::DeleteVertices => delete(topology, selection, Element::Vertex),
        ModelAction::DeleteEdges => delete(topology, selection, Element::Edge),
        ModelAction::DeleteFaces => delete(topology, selection, Element::Face),
        ModelAction::DissolveVertices => dissolve(topology, selection, Element::Vertex),
        ModelAction::DissolveEdges => dissolve(topology, selection, Element::Edge),
        ModelAction::DissolveFaces => dissolve(topology, selection, Element::Face),
        ModelAction::Connect => connect(topology, selection),
        ModelAction::Fill => fill(topology, selection),
        ModelAction::FlipNormals => flip(topology, selection),
        ModelAction::FaceOutside => face_outside(topology, selection),
        ModelAction::ShadeSmooth => shade(topology, selection, true),
        ModelAction::ShadeFlat => shade(topology, selection, false),
        ModelAction::MarkHard => mark_hard(topology, selection, true),
        ModelAction::ClearHard => mark_hard(topology, selection, false),
    }
}

fn chosen(stage: &Stage, choice: Choice, finder: Option<&Finder>) -> Result<Selection, Refusal> {
    let topology = stage.topology();
    let selection = &stage.selection;
    let kind = selection.kind();
    Ok(match choice {
        Choice::All => Selection::all(topology, kind),
        Choice::Invert => selection.invert(topology),
        Choice::Kind(kind) => selection.converted(topology, kind),
        Choice::More => selection.grown(topology),
        Choice::Less => selection.shrunk(topology),
        Choice::Linked => selection.linked(topology),
        Choice::LinkedTo(item) => {
            let linked = Selection::of(topology, kind, [item]).linked(topology);
            Selection::of(topology, kind, selection.items().chain(linked.items()))
        }
        Choice::Loops => {
            let edges = selection.converted(topology, Element::Edge);
            if edges.is_empty() {
                return Err(Refusal("Select an edge first.".into()));
            }
            // An edge in a loop that was found already leads to the same one.
            let mut all = Selection::none(topology, Element::Edge);
            for edge in edges.items() {
                if !all.has(edge) {
                    for edge in select::edge_loop(topology, edge) {
                        all.set(edge, true);
                    }
                }
            }
            all.converted(topology, kind)
        }
        Choice::Box {
            view,
            low,
            high,
            add,
            remove,
        } => {
            let finder = finder.expect("a finder for a box");
            let found = pick::in_box(finder, &view, kind, low, high);
            if remove {
                let found = Selection::of(topology, kind, found);
                let kept = selection.items().filter(|item| !found.has(*item));
                Selection::of(topology, kind, kept)
            } else {
                let before = selection.items().filter(|_| add);
                Selection::of(topology, kind, before.chain(found))
            }
        }
    })
}

/// Work out a preview, by moving what is shown already if the faces are the same.
fn make(
    base: &Stage,
    space: &Space,
    order: Order,
    shown: Option<Preview>,
) -> Result<Preview, Failed> {
    let mut patch = match patch(base, space, order) {
        Ok(patch) => patch,
        Err(refusal) => {
            let shown = shown.map(Box::new);
            return Err(Failed { refusal, shown });
        }
    };
    if let Some(mut shown) = shown {
        match shown.patched.follow(&base.mesh, patch) {
            Ok(_) => {
                shown.order = order;
                shown.stage.mesh = shown.patched.mesh.clone();
                shown.stage.middle = Arc::default();
                return Ok(shown);
            }
            Err(other) => patch = *other,
        }
    }
    let moves_only = patch.faces.is_empty() && patch.removed.is_empty();
    let patched = Patched::new(&base.mesh, &base.links, patch)?;
    let stage = if moves_only {
        Stage {
            mesh: patched.mesh.clone(),
            middle: Arc::default(),
            ..base.clone()
        }
    } else {
        let kind = base.selection.kind();
        let selection = Selection::from_picked(patched.topology(), kind, &patched.picked);
        Stage::with(patched.mesh.clone(), patched.links.clone(), selection)
    };
    Ok(Preview {
        order,
        patched,
        stage,
    })
}

/// Middle of the selected vertices in the scene.
pub(super) fn center(stage: &Stage, space: &Space) -> Option<Vec3> {
    let center = stage.middle().center?;
    Some(space.world.transform_point3(center))
}

/// Average direction of the selected faces in the scene.
pub(super) fn direction(stage: &Stage, space: &Space) -> Option<Vec3> {
    let normal = space.inverse.matrix3.transpose() * Vec3A::from(stage.middle().direction);
    Vec3::from(normal).try_normalize()
}

const HUGE: f32 = 1.0e6;

pub(super) fn patch(stage: &Stage, space: &Space, order: Order) -> Result<Patch, Refusal> {
    const TOO_LARGE: Refusal = Refusal(std::borrow::Cow::Borrowed(
        "Enter a number of a reasonable size.",
    ));
    let topology = stage.topology();
    let selection = &stage.selection;
    let checked = |value: f32| {
        let usable = value.is_finite() && value.abs() <= HUGE;
        usable.then_some(value).ok_or(TOO_LARGE)
    };
    let length = |value: f32| Ok::<f32, Refusal>(checked(value)? / space.scale);
    let vector = |value: [f32; 3]| {
        let [x, y, z] = value;
        Ok::<Vec3, Refusal>(Vec3::new(checked(x)?, checked(y)?, checked(z)?))
    };
    match order.operation {
        ModelOperation::Move { offset, soft } => {
            let offset = space.inverse.transform_vector3(vector(offset)?);
            moved(stage, length(soft)?, |point, share| {
                Motion::Move(offset).apply(point, share)
            })
        }
        ModelOperation::Rotate { axis, angle, soft } => {
            let axis = vector(axis)?.try_normalize().ok_or(TOO_LARGE)?;
            let motion = Motion::Rotate {
                center: center(stage, space).unwrap_or_default(),
                axis,
                angle: checked(angle)?.to_radians(),
            };
            moved(stage, length(soft)?, |point, share| {
                let point = space.world.transform_point3(point);
                space.inverse.transform_point3(motion.apply(point, share))
            })
        }
        ModelOperation::Scale {
            factors,
            local,
            soft,
        } => {
            let motion = Motion::Scale {
                center: center(stage, space).unwrap_or_default(),
                basis: if local {
                    space.rotation
                } else {
                    Quat::IDENTITY
                },
                factors: vector(factors)?,
            };
            moved(stage, length(soft)?, |point, share| {
                let point = space.world.transform_point3(point);
                space.inverse.transform_point3(motion.apply(point, share))
            })
        }
        ModelOperation::Extrude { distance, along } => {
            let along = match along {
                ExtrudeAlong::Together => Extrusion::Together,
                ExtrudeAlong::Normals => Extrusion::AlongNormals,
                ExtrudeAlong::Each => Extrusion::Each,
            };
            extrude_faces(topology, selection, along, length(distance)?)
        }
        ModelOperation::ExtrudeEdges { offset } => {
            let offset = space.inverse.transform_vector3(vector(offset)?);
            extrude_edges(topology, selection, offset)
        }
        ModelOperation::Inset { width, depth, each } => {
            inset(topology, selection, each, length(width)?, length(depth)?)
        }
        ModelOperation::Bevel { width, segments } => {
            bevel(topology, selection, length(width)?, segments)
        }
        ModelOperation::LoopCut { cuts, slide } => {
            let known = (order.edge as usize) < topology.edge_slots();
            if !known || !topology.has_edge(order.edge) {
                return Err(Refusal("Point at an edge to cut across.".into()));
            }
            loop_cut(topology, order.edge, cuts.clamp(1, 1000), checked(slide)?)
        }
        ModelOperation::Subdivide { cuts } => subdivide(topology, selection, cuts),
        ModelOperation::MergeByDistance { distance } => {
            let distance = length(distance)?.max(0.0);
            merge(topology, selection, MergeAt::Distance(distance))
        }
        ModelOperation::Bridge { segments, twist } => bridge(topology, selection, segments, twist),
    }
}

fn moved(stage: &Stage, soft: f32, place: impl Fn(Vec3, f32) -> Vec3) -> Result<Patch, Refusal> {
    let topology = stage.topology();
    if stage.selection.is_empty() {
        return Err(Refusal("Select what to move first.".into()));
    }
    let weights = select::soft_weights(topology, &stage.selected().vertices, soft);
    let place = |(vertex, share): (u32, f32)| (vertex, place(stage.mesh.position(vertex), share));
    Ok(Patch {
        moved: weights.into_iter().map(place).collect(),
        ..Patch::default()
    })
}

/// The lines of a loop cut before it is made, in the scene.
pub(super) fn loop_preview(session: &Session, edge: u32, cuts: u32) -> Vec<[Vec3; 2]> {
    let lines = tools::loop_lines(session.now.topology(), edge, cuts, 0.0);
    let world = |p: Vec3| session.space.world.transform_point3(p);
    lines.into_iter().map(|line| line.map(world)).collect()
}
