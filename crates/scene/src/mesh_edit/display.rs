//! What the scene shows of the edited polygons.
//!
//! The object's own mesh is hidden while it is edited. Groups of faces have entities
//! below it instead, so moving a few vertices uploads only their surroundings, and a
//! selection only the overlay of the groups it changes. The object's own material
//! never changes.
//!
//! The display remembers what it shows and compares it with the session in every
//! frame. Few changed groups are replaced in the same frame. After a larger change a
//! thread finds out what is different and draws it. If that is most of the surface, it
//! makes hidden groups beside the visible ones, which take their place when all are
//! there. Otherwise the changed groups are replaced together. Either way no frame shows
//! half of a change.

use super::control::Controls;
use super::detail::{Detail, Lens};
use super::dirty::{Dirty, Effort, Groups, between};
use super::group_mesh::{Drawn, Extent, GROUP, Picture, Task, draw};
use super::overlay::Overlay;
use super::session::{LARGE, Session, Stage};
use super::view::Sighting;
use super::{MeshEditState, ModelDisplay};
use crate::edit_mode::{ShownHeight, layers_of, layers_seen};
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::{NoAutoAabb, RenderLayers};
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::picking::prelude::Pickable;
use bevy::prelude::*;
use painting::poly_mesh::search::Order;
use rayon::prelude::*;
use std::sync::mpsc::{Receiver, TryRecvError};
#[cfg(target_arch = "wasm32")]
use std::sync::mpsc::{Sender as BatchSender, channel};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{SyncSender as BatchSender, sync_channel};
use std::sync::{Arc, Mutex};

/// Groups that are made and uploaded within a frame.
const SOON: usize = 8;
/// Groups of an object that is so small that it is shown at once.
const SMALL: usize = 24;
/// Groups that a thread sends at a time. A frame takes over one such batch.
const BATCH: usize = 64;
/// Groups out of view that keep their wires and points.
const MOST_UNSEEN: usize = 512;

struct Part {
    entity: Entity,
    mesh: Handle<Mesh>,
}

struct Group {
    surface: Part,
    extent: Extent,
    detail: Detail,
    wires: Option<Part>,
    /// Wide edges, points and tinted faces, if there are any.
    marks: Option<Part>,
    /// Shows the mesh of the surface again in the color of the selection.
    tint: Option<Entity>,
}

impl Group {
    fn entities(&self) -> impl Iterator<Item = Entity> {
        let over = [&self.wires, &self.marks].map(|part| part.as_ref().map(|part| part.entity));
        let [wires, marks] = over;
        [Some(self.surface.entity), wires, marks, self.tint]
            .into_iter()
            .flatten()
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Counts {
    pub totals: [usize; 3],
    pub selected: [usize; 3],
}

impl Counts {
    fn of(stage: &Stage) -> Self {
        Self {
            totals: stage.totals(),
            selected: stage.selected().counts,
        }
    }
}

/// Materials of the overlay.
struct Materials {
    marks: Handle<Overlay>,
    tint: Handle<Overlay>,
    see_through: bool,
}

/// How groups that a thread draws get into the scene.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// All groups are new, and hidden until the last one is there.
    Whole,
    /// Some are replaced, all in the same frame.
    Together,
    /// Some are replaced as they come. For wires and marks, which need not wait.
    Piecemeal,
}

/// What a thread will draw.
struct Plan {
    order: Arc<Order>,
    way: Way,
    count: usize,
}

/// What a thread that draws groups sends.
enum Sent {
    /// It comes before any group.
    Plan(Plan),
    Groups(Vec<(usize, Drawn)>),
}

/// Groups that a thread is drawing.
struct Update {
    stage: Stage,
    /// Nothing until the thread knows.
    plan: Option<Plan>,
    parts: Mutex<Receiver<Sent>>,
    done: usize,
}

impl Update {
    fn new(stage: Stage, parts: Mutex<Receiver<Sent>>) -> Self {
        Self {
            stage,
            plan: None,
            parts,
            done: 0,
        }
    }
    fn is(&self, way: Way) -> bool {
        self.plan.as_ref().is_some_and(|plan| plan.way == way)
    }
    fn is_done(&self) -> bool {
        self.plan
            .as_ref()
            .is_some_and(|plan| plan.count == self.done)
    }
}

/// Entities that currently show the polygons.
#[derive(Default)]
pub(super) struct Display {
    /// What `groups` show.
    shown: Option<Picture>,
    groups: Vec<Group>,
    /// Hidden groups that will replace the others.
    coming: Vec<Group>,
    update: Option<Update>,
    counts: Counts,
    /// The state for which the handles were placed.
    placed: Option<Stage>,
    /// The camera for which the detail was chosen.
    lens: Option<Lens>,
    materials: Option<Materials>,
    /// Layers of the target, which is hidden while its groups are shown.
    layers: Option<RenderLayers>,
    hidden: bool,
}

impl Display {
    pub fn counts(&self) -> Counts {
        self.counts
    }
    /// The entities show this, and nothing else is on its way.
    #[cfg(test)]
    pub fn shows(&self, stage: &Stage) -> bool {
        let shown = self.shown.as_ref();
        self.update.is_none() && shown.is_some_and(|shown| shown.stage.is_same(stage))
    }
    /// One line for the user while nothing of the object can be edited yet.
    pub fn progress(&self) -> Option<String> {
        let update = self
            .update
            .as_ref()
            .filter(|update| update.is(Way::Whole))?;
        let plan = update.plan.as_ref().filter(|plan| plan.count > 400)?;
        let part = update.done * 100 / plan.count;
        Some(format!("Showing the changed object... {part} %"))
    }

    /// Remove everything and show the target's own mesh again.
    pub fn close(&mut self, world: &mut World, target: Option<Entity>) {
        self.update = None;
        for group in self.groups.drain(..).chain(self.coming.drain(..)) {
            for entity in group.entities() {
                world.try_despawn(entity).ok();
            }
        }
        if let Some(target) = target.filter(|_| self.hidden)
            && let Ok(mut target) = world.get_entity_mut(target)
        {
            match self.layers.take() {
                Some(layers) => target.insert(layers),
                None => target.remove::<RenderLayers>(),
            };
        }
    }
}

/// Draw groups on all threads.
fn draw_all(picture: &Picture, tasks: &[Task], lens: Option<&Lens>) -> Vec<(usize, Drawn)> {
    let tasks = tasks.par_iter();
    tasks
        .map(|task| (task.group, draw(picture, task, lens)))
        .collect()
}

/// Draw groups in batches until nobody wants them any more.
fn send(
    sender: &BatchSender<Sent>,
    picture: &Picture,
    tasks: &[Task],
    way: Way,
    lens: Option<&Lens>,
) {
    let plan = Plan {
        order: picture.order.clone(),
        way,
        count: tasks.len(),
    };
    if sender.send(Sent::Plan(plan)).is_err() {
        return;
    }
    let batch = match way {
        Way::Together => tasks.len().max(1),
        Way::Whole | Way::Piecemeal => BATCH,
    };
    for tasks in tasks.chunks(batch) {
        let drawn = draw_all(picture, tasks, lens);
        if sender.send(Sent::Groups(drawn)).is_err() {
            return;
        }
    }
}

fn spawn(work: impl FnOnce(BatchSender<Sent>) + Send + 'static) -> Mutex<Receiver<Sent>> {
    // One batch waits while the next one is made. More would only fill the memory.
    #[cfg(not(target_arch = "wasm32"))]
    let (sender, parts) = sync_channel(1);
    // Without a worker the plan and all batches must fit before the next poll.
    #[cfg(target_arch = "wasm32")]
    let (sender, parts) = channel();
    if let Err(error) = crate::background::start("mesh display", move || work(sender)) {
        error!("Cannot start a thread: {error}");
    }
    Mutex::new(parts)
}

/// Puts drawn groups into the scene.
struct Stagehand<'w, 's> {
    commands: Commands<'w, 's>,
    /// Only touched for a change, as others look at all meshes after each.
    meshes: ResMut<'w, Assets<Mesh>>,
    target: Entity,
    material: Option<MeshMaterial3d<StandardMaterial>>,
    layers: Option<RenderLayers>,
    marks: Option<Handle<Overlay>>,
    tint: Option<Handle<Overlay>>,
}

impl Stagehand<'_, '_> {
    /// An entity of the display. Its bounds are known, because the renderer takes the
    /// mesh away.
    fn spawn(&mut self, mesh: Handle<Mesh>, bounds: Aabb, visible: Visibility) -> Entity {
        let mut entity = self.commands.spawn((
            (ModelDisplay, ChildOf(self.target), Mesh3d(mesh)),
            (Pickable::IGNORE, bounds, NoAutoAabb, visible),
        ));
        if let Some(layers) = &self.layers {
            entity.insert(layers.clone());
        }
        entity.id()
    }
    fn cover(&mut self, entity: Entity, material: Option<Handle<Overlay>>) {
        let mut entity = self.commands.entity(entity);
        entity.insert((NotShadowCaster, NotShadowReceiver));
        // The wireframe of all triangles would draw over the edges of the polygons.
        #[cfg(feature = "wireframe")]
        entity.insert(bevy::pbr::wireframe::NoWireframe);
        if let Some(material) = material {
            entity.insert(MeshMaterial3d(material));
        }
    }
    fn replace(&mut self, part: &Part, mesh: Mesh, bounds: Aabb) {
        // The handle keeps the ID in use, so this cannot fail.
        let _ = self.meshes.insert(part.mesh.id(), mesh);
        self.commands.entity(part.entity).insert(bounds);
    }
    fn overlay(
        &mut self,
        part: &mut Option<Part>,
        mesh: Option<Mesh>,
        bounds: Aabb,
        visible: Visibility,
    ) {
        match (part.as_ref(), mesh) {
            (Some(old), Some(mesh)) => self.replace(old, mesh, bounds),
            (None, Some(mesh)) => {
                let mesh = self.meshes.add(mesh);
                let entity = self.spawn(mesh.clone(), bounds, visible);
                self.cover(entity, self.marks.clone());
                *part = Some(Part { entity, mesh });
            }
            (Some(_), None) => {
                let old = part.take().expect("the part of this arm");
                self.commands.entity(old.entity).try_despawn();
            }
            (None, None) => {}
        }
    }

    /// Replace a group or add the next one.
    fn install(
        &mut self,
        groups: &mut Vec<Group>,
        (i, drawn): (usize, Drawn),
        visible: Visibility,
    ) {
        let Drawn {
            surface,
            wires,
            marks,
            tinted,
            detail,
        } = drawn;
        if let Some((mesh, extent)) = surface {
            let bounds = extent.aabb();
            match groups.get_mut(i) {
                Some(group) => {
                    self.replace(&group.surface, mesh, bounds);
                    group.extent = extent;
                    if let Some(tint) = group.tint {
                        self.commands.entity(tint).insert(bounds);
                    }
                }
                None => {
                    assert_eq!(i, groups.len(), "groups come in their order");
                    let mesh = self.meshes.add(mesh);
                    let entity = self.spawn(mesh.clone(), bounds, visible);
                    if let Some(material) = &self.material {
                        self.commands.entity(entity).insert(material.clone());
                    }
                    groups.push(Group {
                        surface: Part { entity, mesh },
                        extent,
                        detail,
                        wires: None,
                        marks: None,
                        tint: None,
                    });
                }
            }
        }
        let group = &mut groups[i];
        group.detail = detail;
        let bounds = group.extent.aabb();
        self.overlay(&mut group.wires, wires, bounds, visible);
        self.overlay(&mut group.marks, marks, bounds, visible);
        match group.tint {
            None if tinted => {
                let entity = self.spawn(group.surface.mesh.clone(), bounds, visible);
                self.cover(entity, self.tint.clone());
                group.tint = Some(entity);
            }
            Some(entity) if !tinted => {
                self.commands.entity(entity).try_despawn();
                group.tint = None;
            }
            _ => {}
        }
    }

    fn remove(&mut self, groups: impl Iterator<Item = Group>) {
        for entity in groups.flat_map(|group| group.entities().collect::<Vec<_>>()) {
            self.commands.entity(entity).try_despawn();
        }
    }
}

fn task(group: usize, surface: bool, known: &[(Extent, Detail)]) -> Task {
    let known = known.get(group);
    Task {
        group,
        surface,
        extent: known.map(|(extent, _)| *extent),
        before: known.map_or(Detail::default(), |(_, detail)| *detail),
    }
}

fn tasks(groups: Groups, known: &[(Extent, Detail)]) -> Vec<Task> {
    let surfaces = groups
        .surfaces
        .iter()
        .map(|group| task(*group, true, known));
    let overlays = groups
        .overlays
        .iter()
        .map(|group| task(*group, false, known));
    surfaces.chain(overlays).collect()
}

impl Display {
    /// Begin to show another state, and finish if that is quick.
    /// `order` is one that is known already.
    fn turn_to(
        &mut self,
        stage: Stage,
        order: Option<Arc<Order>>,
        lens: Option<&Lens>,
        hand: &mut Stagehand,
    ) {
        self.counts = Counts::of(&stage);
        let Some(shown) = &self.shown else {
            if stage.mesh.face_slots() > SMALL * GROUP {
                return self.begin(stage, None, order, lens);
            }
            let picture = Picture::new(stage);
            return self.show_all(picture, lens, hand);
        };
        let groups = match between(shown, &stage, Effort::QUICK) {
            Dirty::Some(groups) => groups,
            Dirty::Everything
                if stage.mesh.face_slots() <= SMALL * GROUP && self.groups.len() <= SMALL =>
            {
                let picture = Picture::new(stage);
                return self.show_all(picture, lens, hand);
            }
            Dirty::Everything | Dirty::Unknown => {
                let shown = shown.clone();
                return self.begin(stage, Some(shown), None, lens);
            }
        };
        let few = groups.surfaces.len() <= SOON && groups.overlays.len() <= 4 * SOON;
        if !few {
            let shown = shown.clone();
            return self.begin(stage, Some(shown), None, lens);
        }
        let order = shown.order.clone();
        let tasks = tasks(groups, &self.known());
        self.show_now(Picture { stage, order }, &tasks, lens, hand);
    }

    /// Place and detail of the groups in the scene.
    fn known(&self) -> Vec<(Extent, Detail)> {
        let groups = self.groups.iter();
        groups.map(|group| (group.extent, group.detail)).collect()
    }

    fn show_all(&mut self, picture: Picture, lens: Option<&Lens>, hand: &mut Stagehand) {
        let known = self.known();
        let tasks = (0..picture.group_count()).map(|group| task(group, true, &known));
        let tasks: Vec<Task> = tasks.collect();
        self.show_now(picture, &tasks, lens, hand);
    }

    fn show_now(
        &mut self,
        picture: Picture,
        tasks: &[Task],
        lens: Option<&Lens>,
        hand: &mut Stagehand,
    ) {
        for drawn in draw_all(&picture, tasks, lens) {
            hand.install(&mut self.groups, drawn, Visibility::Inherited);
        }
        self.settle(picture, hand);
    }

    /// `groups` show this picture now.
    fn settle(&mut self, picture: Picture, hand: &mut Stagehand) {
        let count = picture.group_count().min(self.groups.len());
        hand.remove(self.groups.drain(count..));
        self.shown = Some(picture);
    }

    /// Replace the overlays of some groups as they are finished.
    fn begin_overlays(&mut self, picture: Picture, tasks: Vec<Task>, lens: Option<&Lens>) {
        let (stage, lens) = (picture.stage.clone(), lens.copied());
        let parts = spawn(move |sender| {
            send(&sender, &picture, &tasks, Way::Piecemeal, lens.as_ref());
        });
        self.update = Some(Update::new(stage, parts));
    }

    /// Let a thread find out what is different, and draw it.
    fn begin(
        &mut self,
        stage: Stage,
        shown: Option<Picture>,
        order: Option<Arc<Order>>,
        lens: Option<&Lens>,
    ) {
        let (known, lens) = (self.known(), lens.copied());
        let now = stage.clone();
        let parts = spawn(move |sender| {
            let lens = lens.as_ref();
            let dirty = shown
                .as_ref()
                .map(|shown| (between(shown, &now, Effort::ANY), shown.order.clone()));
            let (picture, known) = match dirty {
                Some((Dirty::Some(groups), order)) => {
                    let picture = Picture { stage: now, order };
                    if groups.surfaces.len() <= picture.group_count() / 3 {
                        let way = match groups.surfaces.is_empty() {
                            true => Way::Piecemeal,
                            false => Way::Together,
                        };
                        return send(&sender, &picture, &tasks(groups, &known), way, lens);
                    }
                    (picture, known)
                }
                // Groups with other faces have nothing in common with those before.
                _ => {
                    let picture = match order {
                        Some(order) => Picture { stage: now, order },
                        None => Picture::new(now),
                    };
                    (picture, Vec::new())
                }
            };
            let tasks = (0..picture.group_count()).map(|group| Task {
                extent: None,
                ..task(group, true, &known)
            });
            let tasks: Vec<Task> = tasks.collect();
            send(&sender, &picture, &tasks, Way::Whole, lens);
        });
        self.update = Some(Update::new(stage, parts));
    }

    /// Take over what a thread has drawn, as much as fits into a frame.
    fn receive(&mut self, hand: &mut Stagehand) {
        let Some(mut update) = self.update.take() else {
            return;
        };
        let mut broken = false;
        while !update.is_done() {
            let sent = update
                .parts
                .get_mut()
                .expect("only one receiver")
                .try_recv();
            match sent {
                Ok(Sent::Plan(plan)) => update.plan = Some(plan),
                Ok(Sent::Groups(drawn)) => {
                    update.done += drawn.len();
                    let (groups, visible) = match update.is(Way::Whole) {
                        true => (&mut self.coming, Visibility::Hidden),
                        false => (&mut self.groups, Visibility::Inherited),
                    };
                    for drawn in drawn {
                        hand.install(groups, drawn, visible);
                    }
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    error!("The edited mesh could not be drawn completely");
                    broken = true;
                    break;
                }
            }
        }
        if !broken && !update.is_done() {
            self.update = Some(update);
            return;
        }
        if update.is(Way::Whole) {
            for entity in self.coming.iter().flat_map(Group::entities) {
                hand.commands.entity(entity).insert(Visibility::Inherited);
            }
            let old = std::mem::replace(&mut self.groups, std::mem::take(&mut self.coming));
            hand.remove(old.into_iter());
        }
        let stage = update.stage;
        let picture = match update.plan {
            Some(Plan { order, .. }) => Picture { stage, order },
            None => Picture::new(stage),
        };
        self.settle(picture, hand);
    }

    /// Give groups wires and points when they are near enough, and take them away
    /// again.
    fn refine(&mut self, lens: Option<&Lens>, hand: &mut Stagehand) {
        let (Some(shown), Some(lens)) = (&self.shown, lens) else {
            return;
        };
        if self.lens == Some(*lens) {
            return;
        }
        let picture = shown.clone();
        let detailed = self
            .groups
            .iter()
            .filter(|group| group.detail.wires)
            .count();
        let mut tasks = Vec::new();
        for (i, group) in self.groups.iter().enumerate() {
            let wanted = match lens.sees(&group.extent) {
                true => lens.detail(&group.extent, group.detail),
                false if detailed > MOST_UNSEEN => lens.least(),
                false => continue,
            };
            if wanted != group.detail {
                tasks.push(Task {
                    group: i,
                    surface: false,
                    extent: Some(group.extent),
                    before: group.detail,
                });
            }
            if tasks.len() == BATCH {
                break;
            }
        }
        if tasks.is_empty() {
            self.lens = Some(*lens);
        } else if tasks.len() <= 2 {
            self.show_now(picture, &tasks, Some(lens), hand);
        } else {
            self.begin_overlays(picture, tasks, Some(lens));
        }
    }
}

/// Bring the entities in line with the session.
pub(super) fn show(
    mut state: ResMut<MeshEditState>,
    meshes: ResMut<Assets<Mesh>>,
    overlays: Option<ResMut<Assets<Overlay>>>,
    targets: Query<(
        Option<&MeshMaterial3d<StandardMaterial>>,
        Option<&RenderLayers>,
        ShownHeight,
    )>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&Projection>), With<crate::MainCamera>>,
    mut commands: Commands,
) {
    let state = state.bypass_change_detection();
    let Some(session) = &mut state.session else {
        return;
    };
    let (display, controls) = (&mut state.display, &mut state.controls);
    let target = session.entity;
    let Ok((material, layers, height)) = targets.get(target) else {
        return;
    };
    if !display.hidden {
        display.layers = layers_seen(layers, height);
    }
    place_handles(display, controls, session);
    if let Some(mut overlays) = overlays {
        display.choose_materials(&mut overlays, controls.see_through, &mut commands);
    }
    let materials = display.materials.as_ref();
    let mut hand = Stagehand {
        commands,
        meshes,
        target,
        material: material.cloned(),
        layers: display.layers.clone(),
        marks: materials.map(|materials| materials.marks.clone()),
        tint: materials.map(|materials| materials.tint.clone()),
    };
    let stage = session.shown();
    let view = cameras.single().ok().and_then(Sighting::through);
    let view = view.map(|view| view.local(&session.space, true));
    let lens = view.map(|view| Lens::new(view, stage, LARGE));
    let lens = lens.as_ref();
    let is_shown = |display: &Display| {
        let shown = display.shown.as_ref();
        shown.is_some_and(|shown| shown.stage.is_same(stage))
    };
    let changes = |update: &Update| !update.is(Way::Piecemeal);
    if display.update.as_ref().is_some_and(changes) && is_shown(display) {
        // It was taken back before it could be seen.
        display.update = None;
        display.counts = Counts::of(stage);
        hand.remove(std::mem::take(&mut display.coming).into_iter());
    }
    display.receive(&mut hand);
    if display.update.is_none() {
        if is_shown(display) {
            display.refine(lens, &mut hand);
        } else {
            display.lens = None;
            display.turn_to(stage.clone(), session.order(), lens, &mut hand);
        }
    }
    if !display.hidden && !display.groups.is_empty() {
        display.hidden = true;
        layers_of(target, layers, height, &mut hand.commands);
        hand.commands.entity(target).insert(RenderLayers::none());
    }
    session.display_busy = display.update.is_some();
}

fn place_handles(display: &mut Display, controls: &mut Controls, session: &Session) {
    let placed = display.placed.as_ref();
    if !controls.is_busy() && !placed.is_some_and(|stage| stage.is_same(session.now())) {
        controls.place_handles(session);
        display.placed = Some(session.now().clone());
    }
}

impl Display {
    fn choose_materials(
        &mut self,
        overlays: &mut Assets<Overlay>,
        see_through: bool,
        commands: &mut Commands,
    ) {
        let known = self.materials.as_ref();
        if known.is_some_and(|known| known.see_through == see_through) {
            return;
        }
        let marks = overlays.add(Overlay::new(see_through));
        let tint = overlays.add(Overlay::tint(see_through));
        for group in self.groups.iter().chain(&self.coming) {
            for part in [&group.wires, &group.marks].into_iter().flatten() {
                let mut entity = commands.entity(part.entity);
                entity.insert(MeshMaterial3d(marks.clone()));
            }
            if let Some(entity) = group.tint {
                let mut entity = commands.entity(entity);
                entity.insert(MeshMaterial3d(tint.clone()));
            }
        }
        self.materials = Some(Materials {
            marks,
            tint,
            see_through,
        });
    }
}
