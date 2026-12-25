//! What the scene shows of the edited polygons.
//!
//! The object's own mesh is hidden while it is edited. Groups of faces have entities
//! below it instead, so moving a few vertices uploads only their surroundings, and a
//! selection only the overlay of the groups it changes. The object's own material
//! never changes.

use super::control::{Controls, Running};
use super::object::to_asset;
use super::overlay::Overlay;
use super::session::Session;
use super::view::Sighting;
use super::{MeshEditState, ModelDisplay};
use crate::edit_mode::{ShownHeight, layers_of};
use crate::gizmo::draw_handles;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::picking::prelude::Pickable;
use bevy::prelude::*;
use bevy::render::render_resource::PrimitiveTopology;
use painting::poly_mesh::shading::{face_normals, render_faces};
use painting::poly_mesh::triangulate::triangulate;
use painting::poly_mesh::{Element, Selection, Topology};
use pentimento_ipc::{CoordinateSpace, GizmoAxis, ModelOperation};
use rayon::prelude::*;
use std::ops::Range;

/// Faces that share a mesh asset.
const GROUP: u32 = 8192;
/// Above this many vertices plain points would hide the surface and cost more
/// memory than it. Selected ones still color their edges.
const MOST_POINTS: usize = 300_000;

/// Kinds of wide marks, as the shader knows them.
const FACE: f32 = 0.0;
const EDGE: f32 = 1.0;
const ACTIVE_EDGE: f32 = 2.0;
const POINT: f32 = 3.0;
const SELECTED_POINT: f32 = 4.0;
const ACTIVE_POINT: f32 = 5.0;

struct Part {
    entity: Entity,
    mesh: Handle<Mesh>,
}

struct Group {
    surface: Part,
    wires: Part,
    /// Wide edges, points and tinted faces, if there are any.
    marks: Option<Part>,
    /// Digest of the selection that the overlay shows.
    look: u64,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Counts {
    pub totals: [usize; 3],
    pub selected: [usize; 3],
}

/// Which elements are highlighted.
#[derive(Default)]
struct Marked {
    vertices: Vec<bool>,
    edges: Vec<bool>,
    faces: Vec<bool>,
    kind: Option<Element>,
    active: Option<u32>,
    points: bool,
}

/// Entities that currently show the polygons.
#[derive(Default)]
pub(super) struct Display {
    groups: Vec<Group>,
    normals: Vec<Vec3>,
    marked: Marked,
    counts: Counts,
    /// Material of the overlay, and whether it is the one that surfaces do not hide.
    overlay: Option<(Handle<Overlay>, bool)>,
    /// Layers of the target, which is hidden while its groups are shown.
    layers: Option<RenderLayers>,
    hidden: bool,
}

impl Display {
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Remove everything and show the target's own mesh again.
    pub fn close(&mut self, world: &mut World, target: Option<Entity>) {
        for group in self.groups.drain(..) {
            let parts = [Some(group.surface), Some(group.wires), group.marks];
            for part in parts.into_iter().flatten() {
                world.try_despawn(part.entity).ok();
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

/// Meshes of a group that have to be replaced.
struct Rebuilt {
    group: usize,
    surface: Option<Mesh>,
    wires: Mesh,
    marks: Option<Mesh>,
    look: u64,
}

fn group_faces(group: usize, faces: usize) -> Range<u32> {
    let first = group as u32 * GROUP;
    first..(first + GROUP).min(faces as u32)
}

impl Marked {
    fn of(topology: Topology, selection: &Selection) -> Self {
        Self {
            vertices: selection.vertices(topology),
            edges: selection.edges(topology),
            faces: selection.faces(topology),
            kind: Some(selection.kind()),
            active: selection.last(),
            points: selection.kind() == Element::Vertex
                && topology.mesh.vertex_count() <= MOST_POINTS,
        }
    }

    /// The highlighted elements of a group in one number. Hard edges belong to the
    /// geometry and are not part of it.
    fn digest(&self, topology: Topology, faces: Range<u32>) -> u64 {
        let mut digest = 0xcbf2_9ce4_8422_2325_u64 ^ self.kind.map_or(0, |kind| kind as u64);
        let mut add = |value: u64| {
            digest = (digest ^ value)
                .wrapping_mul(0x0000_0100_0000_01b3)
                .rotate_left(23);
        };
        for face in faces {
            let mut bits = u64::from(self.faces[face as usize]);
            for corner in topology.mesh.face_range(face) {
                let vertex = topology.vertex(corner);
                let edge = topology.edge_of(corner);
                let active = match self.kind {
                    Some(Element::Vertex) => self.active == Some(vertex),
                    Some(Element::Edge) => self.active == Some(edge),
                    _ => false,
                };
                bits = bits.rotate_left(3)
                    ^ u64::from(self.vertices[vertex as usize])
                    ^ u64::from(self.edges[edge as usize]) << 1
                    ^ u64::from(active) << 2;
            }
            add(bits);
        }
        digest
    }

    fn wires(&self, topology: Topology, faces: Range<u32>) -> Mesh {
        let (mut positions, mut states) = (Vec::new(), Vec::new());
        for corner in corners(topology, faces) {
            let edge = topology.edge_of(corner);
            // Every edge belongs to the first face at it.
            if topology.edge_corners(edge)[0] != corner {
                continue;
            }
            let hard = topology.is_crease(edge)
                && topology
                    .edge_corners(edge)
                    .iter()
                    .any(|corner| topology.corner(*corner).hard);
            for vertex in topology.ends(edge) {
                let selected = match self.kind {
                    Some(Element::Vertex) => self.vertices[vertex as usize],
                    _ => self.edges[edge as usize],
                };
                positions.push(topology.mesh.position(vertex).to_array());
                let plain = if hard { 2.0 } else { 0.0 };
                states.push([if selected { 1.0 } else { plain }, 0.0]);
            }
        }
        Mesh::new(
            PrimitiveTopology::LineList,
            RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, states)
    }

    fn marks(&self, topology: Topology, faces: Range<u32>) -> Option<Mesh> {
        let mut quads = Quads::default();
        if self.kind == Some(Element::Face) {
            for face in faces.clone().filter(|f| self.faces[*f as usize]) {
                quads.face(topology, face);
            }
        }
        for corner in corners(topology, faces) {
            let edge = topology.edge_of(corner);
            if self.kind == Some(Element::Edge)
                && self.edges[edge as usize]
                && topology.edge_corners(edge)[0] == corner
            {
                let active = self.active == Some(edge);
                let kind = if active { ACTIVE_EDGE } else { EDGE };
                quads.edge(topology.edge_points(edge), kind);
            }
            let vertex = topology.vertex(corner);
            if self.points && topology.vertex_corners(vertex)[0] == corner {
                let kind = if self.active == Some(vertex) {
                    ACTIVE_POINT
                } else if self.vertices[vertex as usize] {
                    SELECTED_POINT
                } else {
                    POINT
                };
                quads.point(topology.mesh.position(vertex), kind);
            }
        }
        quads.finish()
    }
}

fn corners(topology: Topology<'_>, faces: Range<u32>) -> impl Iterator<Item = u32> + '_ {
    faces.flat_map(move |face| topology.mesh.face_range(face))
}

/// Triangles for marks of a size in pixels.
#[derive(Default)]
struct Quads {
    positions: Vec<[f32; 3]>,
    others: Vec<[f32; 3]>,
    marks: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl Quads {
    fn push(&mut self, position: Vec3, other: Vec3, mark: [f32; 2]) {
        self.positions.push(position.to_array());
        self.others.push(other.to_array());
        self.marks.push(mark);
    }
    fn quad(&mut self) {
        let first = self.positions.len() as u32 - 4;
        self.indices
            .extend([0, 1, 2, 2, 1, 3].map(|corner| first + corner));
    }
    fn edge(&mut self, [a, b]: [Vec3; 2], kind: f32) {
        // Seen from the other end, the sides are swapped.
        self.push(a, b, [kind, 1.0]);
        self.push(a, b, [kind, -1.0]);
        self.push(b, a, [kind, -1.0]);
        self.push(b, a, [kind, 1.0]);
        self.quad();
    }
    fn point(&mut self, at: Vec3, kind: f32) {
        for corner in 0..4 {
            self.push(at, at, [kind, corner as f32]);
        }
        self.quad();
    }
    fn face(&mut self, topology: Topology, face: u32) {
        let points: Vec<Vec3> = topology.mesh.points(face).collect();
        let first = self.positions.len() as u32;
        let mut triangles = Vec::new();
        triangulate(&points, &mut triangles);
        self.indices
            .extend(triangles.into_iter().flatten().map(|corner| first + corner));
        for point in points {
            self.push(point, point, [FACE, 0.0]);
        }
    }
    fn finish(self) -> Option<Mesh> {
        (!self.indices.is_empty()).then(|| {
            Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            )
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.others)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.marks)
            .with_inserted_indices(bevy::mesh::Indices::U32(self.indices))
        })
    }
}

/// Groups that look different after vertices moved. A face changes the light on its
/// neighbours too, because they share smooth normals.
fn touched(topology: Topology, moved: &[u32], normals: &mut [Vec3], groups: usize) -> Vec<bool> {
    let mut dirty = vec![false; groups];
    let mut turned = vec![false; topology.mesh.face_count()];
    let mut around = vec![false; topology.mesh.vertex_count()];
    for vertex in moved {
        for corner in topology.vertex_corners(*vertex) {
            let face = topology.face_of(*corner);
            if std::mem::replace(&mut turned[face as usize], true) {
                continue;
            }
            normals[face as usize] = topology.mesh.area_normal(face);
            for corner in topology.mesh.face_range(face) {
                let vertex = topology.vertex(corner);
                if std::mem::replace(&mut around[vertex as usize], true) {
                    continue;
                }
                for corner in topology.vertex_corners(vertex) {
                    dirty[(topology.face_of(*corner) / GROUP) as usize] = true;
                }
            }
        }
    }
    dirty
}

/// Meshes that no longer show the session.
fn rebuilt(display: &mut Display, session: &mut Session) -> Vec<Rebuilt> {
    let changes = std::mem::take(&mut session.changes);
    let (topology, selection) = session.shown();
    let faces = topology.mesh.face_count();
    let groups = faces.div_ceil(GROUP as usize);
    if changes.everything || changes.selection {
        display.marked = Marked::of(topology, selection);
        let count = |on: &[bool]| on.iter().filter(|on| **on).count();
        display.counts = Counts {
            totals: [
                topology.mesh.vertex_count(),
                topology.edge_count(),
                topology.mesh.face_count(),
            ],
            selected: [
                count(&display.marked.vertices),
                count(&display.marked.edges),
                count(&display.marked.faces),
            ],
        };
    }
    let dirty = if changes.everything {
        display.normals = face_normals(topology);
        vec![true; groups]
    } else if changes.vertices.is_empty() {
        vec![false; groups]
    } else {
        touched(topology, &changes.vertices, &mut display.normals, groups)
    };
    if !changes.selection && !dirty.contains(&true) {
        return Vec::new();
    }
    let (marked, normals, shown) = (&display.marked, &display.normals, &display.groups);
    let looks: Vec<u64> = shown.iter().map(|group| group.look).collect();
    let mapped = topology.mesh.has_uvs();
    (0..groups)
        .into_par_iter()
        .filter_map(|group| {
            let range = group_faces(group, faces);
            let look = marked.digest(topology, range.clone());
            let geometry = dirty[group];
            if !geometry && looks.get(group) == Some(&look) {
                return None;
            }
            let surface =
                geometry.then(|| to_asset(render_faces(topology, normals, range.clone()), mapped));
            Some(Rebuilt {
                group,
                surface,
                wires: marked.wires(topology, range.clone()),
                marks: marked.marks(topology, range),
                look,
            })
        })
        .collect()
}

/// Bring the entities in line with the session.
pub(super) fn show(
    mut state: ResMut<MeshEditState>,
    mut meshes: ResMut<Assets<Mesh>>,
    overlays: Option<ResMut<Assets<Overlay>>>,
    targets: Query<(
        Option<&MeshMaterial3d<StandardMaterial>>,
        Option<&RenderLayers>,
        ShownHeight,
    )>,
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
        display.hidden = true;
        display.layers = layers_of(target, layers, height, &mut commands);
        commands.entity(target).insert(RenderLayers::none());
    }
    let changed = {
        let changes = &session.changes;
        changes.everything || changes.selection || !changes.vertices.is_empty()
    };
    if changed && !controls.is_busy() {
        controls.place_handles(session);
    }
    if let Some(mut overlays) = overlays
        && display
            .overlay
            .as_ref()
            .is_none_or(|(_, see_through)| *see_through != controls.see_through)
    {
        let overlay = overlays.add(Overlay::new(controls.see_through));
        for group in &display.groups {
            let parts = [Some(&group.wires), group.marks.as_ref()];
            for part in parts.into_iter().flatten() {
                commands
                    .entity(part.entity)
                    .insert(MeshMaterial3d(overlay.clone()));
            }
        }
        display.overlay = Some((overlay, controls.see_through));
    }
    if !changed {
        return;
    }
    let rebuilt = rebuilt(display, session);
    let overlay = display.overlay.as_ref().map(|(handle, _)| handle.clone());
    let layers = display.layers.clone();
    let mut spawn = |mesh: Mesh, on_top: bool| {
        let mesh = meshes.add(mesh);
        let shown = (ModelDisplay, ChildOf(target), Mesh3d(mesh.clone()));
        let mut entity = commands.spawn((shown, Pickable::IGNORE));
        if on_top {
            entity.insert((NotShadowCaster, NotShadowReceiver));
            // The wireframe of all triangles would draw over the edges of the polygons.
            #[cfg(feature = "wireframe")]
            entity.insert(bevy::pbr::wireframe::NoWireframe);
            if let Some(overlay) = &overlay {
                entity.insert(MeshMaterial3d(overlay.clone()));
            }
        } else if let Some(material) = material {
            entity.insert(material.clone());
        }
        if let Some(layers) = &layers {
            entity.insert(layers.clone());
        }
        let entity = entity.id();
        Part { entity, mesh }
    };
    let mut replaced = Vec::new();
    let mut unused = Vec::new();
    for part in rebuilt {
        let Some(group) = display.groups.get_mut(part.group) else {
            let surface = part.surface.expect("new groups have new faces");
            display.groups.push(Group {
                surface: spawn(surface, false),
                wires: spawn(part.wires, true),
                marks: part.marks.map(|marks| spawn(marks, true)),
                look: part.look,
            });
            continue;
        };
        group.look = part.look;
        if let Some(surface) = part.surface {
            replaced.push((group.surface.mesh.id(), surface));
        }
        replaced.push((group.wires.mesh.id(), part.wires));
        match (&group.marks, part.marks) {
            (Some(old), Some(marks)) => replaced.push((old.mesh.id(), marks)),
            (None, Some(marks)) => group.marks = Some(spawn(marks, true)),
            (Some(_), None) => unused.extend(group.marks.take()),
            (None, None) => {}
        }
    }
    let groups = display.counts.totals[2].div_ceil(GROUP as usize);
    for group in display.groups.drain(groups.min(display.groups.len())..) {
        unused.extend([group.surface, group.wires]);
        unused.extend(group.marks);
    }
    for (id, mesh) in replaced {
        // The handle keeps the ID in use, so this cannot fail.
        let _ = meshes.insert(id, mesh);
    }
    for part in unused {
        commands.entity(part.entity).try_despawn();
    }
}

const GUIDE: Color = Color::srgb(1.0, 0.85, 0.1);
const REFUSED: Color = Color::srgb(1.0, 0.25, 0.2);

/// Lines of the running tool, and the handles for moving.
pub(super) fn draw_lines(
    state: Res<MeshEditState>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&Projection>), With<crate::MainCamera>>,
    mut gizmos: Gizmos,
) {
    let (Some(session), Ok(camera)) = (&state.session, cameras.single()) else {
        return;
    };
    let Some(view) = Sighting::through(camera) else {
        return;
    };
    let controls = &state.controls;
    let mut line = |a: Vec3, b: Vec3, color: Color| {
        gizmos.line(view.lifted(a), view.lifted(b), color);
    };
    match &controls.running {
        Some(Running::Loop { lines, .. }) => {
            for [a, b] in lines {
                line(*a, *b, GUIDE);
            }
        }
        Some(Running::Knife {
            knife,
            hover,
            way,
            blocked,
        }) => {
            let world = |p: &Vec3| session.space.world.transform_point3(*p);
            for [a, b] in knife.lines() {
                line(world(&a), world(&b), GUIDE);
            }
            let color = if *blocked { REFUSED } else { GUIDE };
            for pair in way.windows(2) {
                line(world(&pair[0]), world(&pair[1]), color);
            }
            if let Some(point) = hover {
                let at = view.lifted(world(&point.place));
                gizmos.circle(view.facing(at), 5.0 * view.pixel_size(at), color);
            }
        }
        Some(Running::Box { from, to }) => {
            let corners = [*from, Vec2::new(to.x, from.y), *to, Vec2::new(from.x, to.y)];
            let points = corners.map(|corner| view.in_front(corner));
            for i in 0..4 {
                gizmos.line(points[i], points[(i + 1) % 4], Color::WHITE);
            }
        }
        Some(Running::Drag(drag)) => draw_drag(controls, drag, &view, session, &mut gizmos),
        Some(Running::Press { .. }) | None => {
            if let Some(pivot) = controls.pivot
                && let Some(geometry) = controls.handles(&view, pivot)
            {
                draw_handles(
                    &mut gizmos,
                    &controls.gizmo,
                    &geometry,
                    pivot,
                    Quat::IDENTITY,
                );
            }
        }
    }
}

/// The axis a movement is held to, and the reach of soft selection.
fn draw_drag(
    controls: &Controls,
    drag: &super::drag::Drag,
    view: &Sighting,
    session: &Session,
    gizmos: &mut Gizmos,
) {
    let turn = match drag.space {
        CoordinateSpace::Global => Quat::IDENTITY,
        CoordinateSpace::Local => session.space.rotation,
    };
    let used = match drag.axis {
        GizmoAxis::None => [false; 3],
        GizmoAxis::X => [true, false, false],
        GizmoAxis::Y => [false, true, false],
        GizmoAxis::Z => [false, false, true],
        GizmoAxis::XY => [true, true, false],
        GizmoAxis::XZ => [true, false, true],
        GizmoAxis::YZ => [false, true, true],
    };
    let colors = [
        Color::srgb(0.95, 0.25, 0.25),
        Color::srgb(0.35, 0.85, 0.25),
        Color::srgb(0.3, 0.45, 1.0),
    ];
    let long = 2000.0 * view.pixel_size(drag.pivot);
    for (i, axis) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
        if used[i] {
            let way = turn * axis * long;
            gizmos.line(drag.pivot - way, drag.pivot + way, colors[i]);
        }
    }
    let soft = match drag.order.operation {
        ModelOperation::Move { soft, .. }
        | ModelOperation::Rotate { soft, .. }
        | ModelOperation::Scale { soft, .. } => soft,
        _ => 0.0,
    };
    if soft > 0.0 && controls.is_busy() {
        gizmos.circle(view.facing(drag.pivot), soft, Color::WHITE);
    }
}
