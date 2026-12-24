//! One object being modeled: its polygons, the selection, the steps for undoing and
//! the preview of a running operation. Nothing here knows about the scene or input.

use bevy::math::{Affine3A, DVec3, Vec3A};
use bevy::prelude::*;
use painting::poly_mesh::tools::{
    self, Extrusion, MergeAt, Motion, bevel, bridge, connect, delete, dissolve, extrude_edges,
    extrude_faces, face_outside, fill, flip, inset, loop_cut, mark_hard, merge, shade, subdivide,
};
use painting::poly_mesh::{
    Element, Links, Patch, Patched, Picked, PolyMesh, Refusal, Selection, Topology, select,
};
use pentimento_ipc::{ExtrudeAlong, ModelAction, ModelOperation};
use std::collections::VecDeque;
use std::sync::Arc;

/// Memory for earlier states. The oldest go first.
const HISTORY_BYTES: usize = 512 << 20;

/// The mesh at one moment.
#[derive(Clone)]
pub(super) struct Stage {
    pub mesh: PolyMesh,
    pub links: Arc<Links>,
    pub selection: Selection,
}

impl Stage {
    pub fn new(mesh: PolyMesh, kind: Element) -> Self {
        let links = Arc::new(Links::new(&mesh));
        let selection = Selection::none(Topology::new(&mesh, &links), kind);
        Self {
            mesh,
            links,
            selection,
        }
    }
    pub fn topology(&self) -> Topology<'_> {
        Topology::new(&self.mesh, &self.links)
    }
    fn of(patched: &Patched, selection: Selection) -> Self {
        Self {
            mesh: patched.mesh.clone(),
            links: patched.links.clone(),
            selection,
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

struct Preview {
    order: Order,
    patched: Patched,
    selection: Selection,
}

/// The newest step while its numbers can still be changed.
struct Last {
    preview: Preview,
    base: Stage,
}

/// What the display has to do since it looked last.
#[derive(Default)]
pub(super) struct Changes {
    pub everything: bool,
    /// Vertices whose surroundings look different.
    pub vertices: Vec<u32>,
    pub selection: bool,
}

pub(super) struct Session {
    pub entity: Entity,
    pub space: Space,
    now: Stage,
    undo: VecDeque<Stage>,
    redo: Vec<Stage>,
    preview: Option<Preview>,
    last: Option<Last>,
    pub changes: Changes,
    /// The object still has to get the current mesh.
    pub edited: bool,
}

impl Session {
    pub fn new(entity: Entity, space: Space, mesh: PolyMesh, kind: Element) -> Self {
        Self {
            entity,
            space,
            now: Stage::new(mesh, kind),
            undo: VecDeque::new(),
            redo: Vec::new(),
            preview: None,
            last: None,
            changes: Changes {
                everything: true,
                ..Changes::default()
            },
            edited: false,
        }
    }

    /// The mesh without the running operation.
    pub fn now(&self) -> &Stage {
        &self.now
    }
    /// What the user sees.
    pub fn shown(&self) -> (Topology<'_>, &Selection) {
        match &self.preview {
            Some(preview) => (preview.patched.topology(), &preview.selection),
            None => (self.now.topology(), &self.now.selection),
        }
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

    /// Change the selection. The numbers of the last operation belong to the old one.
    pub fn select(&mut self, selection: Selection) {
        if self.now.selection != selection {
            self.now.selection = selection;
            self.last = None;
            self.changes.selection = true;
        }
    }

    /// Show the result of an operation without applying it.
    pub fn preview(&mut self, order: Order) -> Result<(), Refusal> {
        let patch = patch(&self.now, &self.space, order)?;
        let shown = self.preview.take();
        match make(&self.now, order, patch, shown) {
            Ok((preview, changes)) => {
                self.preview = Some(preview);
                self.note(changes);
                Ok(())
            }
            Err(refusal) => {
                self.changes.everything = true;
                Err(refusal)
            }
        }
    }

    /// Take the preview away.
    pub fn cancel(&mut self) {
        if self.preview.take().is_some() {
            self.changes.everything = true;
        }
    }

    /// Make the preview the current mesh.
    pub fn apply(&mut self) {
        let Some(preview) = self.preview.take() else {
            return;
        };
        let next = Stage::of(&preview.patched, preview.selection.clone());
        let base = std::mem::replace(&mut self.now, next);
        self.last = Some(Last {
            preview,
            base: base.clone(),
        });
        self.remember(base);
    }

    /// Run an operation at once.
    pub fn run(&mut self, order: Order) -> Result<(), Refusal> {
        self.cancel();
        self.preview(order)?;
        self.apply();
        Ok(())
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
        let order = Order {
            operation,
            ..last.preview.order
        };
        let patch = patch(&last.base, &self.space, order)?;
        // Until now the last result may be shown somewhere, so keep it if this fails.
        let base = last.base.clone();
        let shown = Preview {
            order,
            patched: last.preview.patched.clone(),
            selection: last.preview.selection.clone(),
        };
        let (preview, changes) = make(&base, order, patch, Some(shown))?;
        self.now = Stage::of(&preview.patched, preview.selection.clone());
        self.last = Some(Last { preview, base });
        self.edited = true;
        self.note(changes);
        Ok(())
    }

    pub fn act(&mut self, action: ModelAction) -> Result<(), Refusal> {
        self.cancel();
        let topology = self.now.topology();
        let selection = &self.now.selection;
        let patch = match action {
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
        }?;
        let done = Patched::new(&self.now.mesh, &self.now.links, patch)?;
        let selection = Selection::from_picked(done.topology(), selection.kind(), &done.picked);
        self.replace(Stage::of(&done, selection));
        Ok(())
    }

    /// Take over a mesh that was made elsewhere from the current one.
    pub fn accept(&mut self, mesh: PolyMesh, links: Arc<Links>, picked: &Picked) {
        self.cancel();
        let kind = self.now.selection.kind();
        let selection = Selection::from_picked(Topology::new(&mesh, &links), kind, picked);
        self.replace(Stage {
            mesh,
            links,
            selection,
        });
    }

    fn replace(&mut self, next: Stage) {
        let base = std::mem::replace(&mut self.now, next);
        self.last = None;
        self.changes.everything = true;
        self.remember(base);
    }

    fn remember(&mut self, base: Stage) {
        self.edited = true;
        self.redo.clear();
        self.undo.push_back(base);
        let mut bytes = 0;
        let mut after = Some(&self.now.mesh);
        let mut kept = 0;
        for stage in self.undo.iter().rev() {
            // Links are about as large as the faces they belong to.
            bytes += 3 * stage.mesh.bytes_beside(after);
            if kept > 0 && bytes > HISTORY_BYTES {
                break;
            }
            after = Some(&stage.mesh);
            kept += 1;
        }
        self.undo.drain(..self.undo.len() - kept);
    }

    pub fn undo(&mut self) -> bool {
        self.cancel();
        let Some(before) = self.undo.pop_back() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.now, before));
        self.stepped();
        true
    }

    pub fn redo(&mut self) -> bool {
        self.cancel();
        let Some(after) = self.redo.pop() else {
            return false;
        };
        self.undo.push_back(std::mem::replace(&mut self.now, after));
        self.stepped();
        true
    }

    fn stepped(&mut self) {
        self.last = None;
        self.edited = true;
        self.changes.everything = true;
    }

    /// The mesh as it was given to the object. If its texture was laid out again,
    /// earlier steps no longer fit to it.
    pub fn published(&mut self, mesh: PolyMesh, laid_out: bool) {
        self.edited = false;
        if self.now.mesh != mesh {
            self.now.mesh = mesh;
            self.last = None;
            self.changes.everything = true;
        }
        if laid_out {
            self.undo.clear();
            self.redo.clear();
        }
    }

    /// Earlier steps, for going on after the object was left.
    pub fn into_history(self) -> History {
        History {
            now: self.now.mesh,
            undo: self.undo,
            redo: self.redo,
        }
    }

    /// Go on with the steps of an earlier session if the mesh is still the same.
    pub fn resume(&mut self, history: History) {
        if history.now == self.now.mesh {
            self.undo = history.undo;
            self.redo = history.redo;
        }
    }

    fn note(&mut self, changes: Changes) {
        self.changes.everything |= changes.everything;
        self.changes.selection |= changes.selection;
        if !self.changes.everything {
            self.changes.vertices.extend(changes.vertices);
        }
    }
}

/// Steps of an object that is not being modeled now.
#[derive(Component)]
pub(super) struct History {
    now: PolyMesh,
    undo: VecDeque<Stage>,
    redo: Vec<Stage>,
}

/// Apply a patch, by moving what is shown already if the faces are the same.
fn make(
    base: &Stage,
    order: Order,
    patch: Patch,
    shown: Option<Preview>,
) -> Result<(Preview, Changes), Refusal> {
    let mut patch = patch;
    if let Some(mut shown) = shown {
        match shown.patched.follow(&base.mesh, patch) {
            Ok(vertices) => {
                shown.order = order;
                let changes = Changes {
                    vertices,
                    ..Changes::default()
                };
                return Ok((shown, changes));
            }
            Err(other) => patch = *other,
        }
    }
    let moves_only = patch.faces.is_empty() && patch.removed.is_empty();
    let vertices = patch.moved.iter().map(|(vertex, _)| *vertex).collect();
    let patched = Patched::new(&base.mesh, &base.links, patch)?;
    let kind = base.selection.kind();
    let (selection, changes) = if moves_only {
        let changes = Changes {
            vertices,
            ..Changes::default()
        };
        (base.selection.clone(), changes)
    } else {
        let selection = Selection::from_picked(patched.topology(), kind, &patched.picked);
        let changes = Changes {
            everything: true,
            ..Changes::default()
        };
        (selection, changes)
    };
    let preview = Preview {
        order,
        patched,
        selection,
    };
    Ok((preview, changes))
}

/// Middle of the selected vertices in the scene.
pub(super) fn center(stage: &Stage, space: &Space) -> Option<Vec3> {
    let selected = stage.selection.vertices(stage.topology());
    let (mut sum, mut count) = (DVec3::ZERO, 0u32);
    let points = stage.mesh.positions().iter().zip(&selected);
    for (point, _) in points.filter(|(_, selected)| **selected) {
        sum += point.as_dvec3();
        count += 1;
    }
    (count > 0).then(|| space.world.transform_point3((sum / count as f64).as_vec3()))
}

/// Average direction of the selected faces in the scene.
pub(super) fn direction(stage: &Stage, space: &Space) -> Option<Vec3> {
    let faces = stage.selection.faces(stage.topology());
    let selected = (0..faces.len() as u32).filter(|f| faces[*f as usize]);
    let sum: Vec3 = selected.map(|f| stage.mesh.area_normal(f)).sum();
    let normal = space.inverse.matrix3.transpose() * Vec3A::from(sum);
    Vec3::from(normal).try_normalize()
}

const HUGE: f32 = 1.0e6;

fn patch(stage: &Stage, space: &Space, order: Order) -> Result<Patch, Refusal> {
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
            if order.edge as usize >= topology.edge_count() {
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
    let selected = stage.selection.vertices(topology);
    let weights = select::soft_weights(topology, &selected, soft);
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
