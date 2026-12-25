//! Meshes for a group of faces: the surface, its wires and the marks over it.

use super::detail::{Detail, Lens};
use super::session::Stage;
use bevy::asset::RenderAssetUsages;
use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use bevy::render::render_resource::PrimitiveTopology;
use painting::poly_mesh::search::{Bounds, Order};
use painting::poly_mesh::shading::render_faces;
use painting::poly_mesh::triangulate::triangulate;
use painting::poly_mesh::{Element, Topology};
use std::sync::Arc;

/// Faces that share a mesh asset. They lie near each other, so that a loop across the
/// whole object touches few groups.
pub(super) const GROUP: usize = 4096;
/// Meshes only for drawing. The renderer takes their data instead of copying it.
const USAGE: RenderAssetUsages = RenderAssetUsages::RENDER_WORLD;
/// Marks of selected elements in a group that is too far away for its wires. With more
/// of them, faces are tinted instead.
const FEW_MARKS: usize = 2048;

/// Kinds of wide marks, as the shader knows them.
const FACE: f32 = 0.0;
const EDGE: f32 = 1.0;
const ACTIVE_EDGE: f32 = 2.0;
const POINT: f32 = 3.0;
const SELECTED_POINT: f32 = 4.0;
const ACTIVE_POINT: f32 = 5.0;

/// What entities show or are about to show.
#[derive(Clone)]
pub(super) struct Picture {
    pub stage: Stage,
    pub order: Arc<Order>,
}

impl Picture {
    pub fn new(stage: Stage) -> Self {
        let order = Arc::new(Order::new(&stage.mesh));
        Self { stage, order }
    }
    pub fn group_count(&self) -> usize {
        self.order.group_count(GROUP, &self.stage.mesh)
    }
    fn faces(&self, group: usize) -> impl Iterator<Item = u32> + Clone + '_ {
        self.order.group(group, GROUP, &self.stage.mesh)
    }
}

/// Place and coarseness of a group in the space of the object.
#[derive(Clone, Copy)]
pub(super) struct Extent {
    pub bounds: Bounds,
    /// Usual length of an edge.
    pub edge: f32,
}

impl Extent {
    /// The point of the box closest to another point.
    pub fn nearest(&self, to: Vec3) -> Vec3 {
        if self.bounds.is_empty() {
            return to;
        }
        to.clamp(self.bounds.low, self.bounds.high)
    }
    pub fn aabb(&self) -> Aabb {
        match self.bounds.is_empty() {
            true => Aabb::from_min_max(Vec3::ZERO, Vec3::ZERO),
            false => Aabb::from_min_max(self.bounds.low, self.bounds.high),
        }
    }
}

/// A group that has to be drawn.
#[derive(Clone, Copy)]
pub(super) struct Task {
    pub group: usize,
    /// Its faces changed, and not only the overlay.
    pub surface: bool,
    /// What it was before, if it was there.
    pub extent: Option<Extent>,
    pub before: Detail,
}

/// New meshes for a group.
pub(super) struct Drawn {
    /// Nothing if only the overlay changed.
    pub surface: Option<(Mesh, Extent)>,
    pub wires: Option<Mesh>,
    /// Wide edges, points and tinted faces, if there are any.
    pub marks: Option<Mesh>,
    /// The whole surface is tinted.
    pub tinted: bool,
    pub detail: Detail,
}

/// Make the meshes of a group. Without a camera all of the overlay is drawn.
pub(super) fn draw(picture: &Picture, task: &Task, lens: Option<&Lens>) -> Drawn {
    let group = task.group;
    let surface = task.surface.then(|| draw_surface(picture, group));
    let extent = surface.as_ref().map(|(_, extent)| *extent).or(task.extent);
    let detail = match (lens, extent) {
        (Some(lens), Some(extent)) if lens.sees(&extent) => lens.detail(&extent, task.before),
        (Some(lens), _) => lens.least(),
        (None, _) => Detail {
            wires: true,
            points: picture.stage.selection.kind() == Element::Vertex,
        },
    };
    let (marks, tinted) = marks(picture, group, detail);
    Drawn {
        surface,
        wires: detail.wires.then(|| wires(picture, group)),
        marks,
        tinted,
        detail,
    }
}

fn draw_surface(picture: &Picture, group: usize) -> (Mesh, Extent) {
    let topology = picture.stage.topology();
    let mesh = topology.mesh;
    let (mut area, mut corners) = (0.0f64, 0);
    for face in picture.faces(group) {
        area += f64::from(mesh.area_normal(face).length()) / 2.0;
        corners += mesh.face(face).len();
    }
    let mut shown = render_faces(topology, picture.faces(group));
    if shown.indices.is_empty() {
        // Buffers cannot be empty. This triangle covers no pixel.
        shown.positions.push([0.0; 3]);
        shown.normals.push([0.0, 1.0, 0.0]);
        shown.uvs.push([0.0; 2]);
        shown.indices.extend([0; 3]);
    }
    let mut asset = super::object::to_asset(shown, mesh.has_uvs());
    asset.asset_usage = USAGE;
    let extent = Extent {
        bounds: Bounds::of(mesh, picture.faces(group)),
        // As if all faces were squares.
        edge: (area / (corners as f64 / 4.0).max(1.0)).sqrt() as f32,
    };
    (asset, extent)
}

fn wires(picture: &Picture, group: usize) -> Mesh {
    let topology = picture.stage.topology();
    let selected = picture.stage.selected();
    let by_vertex = picture.stage.selection.kind() == Element::Vertex;
    let (mut positions, mut states) = (Vec::new(), Vec::new());
    for corner in corners(topology, picture.faces(group)) {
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
            let selected = match by_vertex {
                true => selected.vertices.has(vertex),
                false => selected.edges.has(edge),
            };
            positions.push(topology.mesh.position(vertex).to_array());
            let plain = if hard { 2.0 } else { 0.0 };
            states.push([if selected { 1.0 } else { plain }, 0.0]);
        }
    }
    if positions.is_empty() {
        positions.resize(2, [0.0; 3]);
        states.resize(2, [0.0; 2]);
    }
    Mesh::new(PrimitiveTopology::LineList, USAGE)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, states)
}

/// Marks over the surface, and whether all of it is tinted instead.
fn marks(picture: &Picture, group: usize, detail: Detail) -> (Option<Mesh>, bool) {
    let topology = picture.stage.topology();
    let selected = picture.stage.selected();
    let kind = picture.stage.selection.kind();
    let active = picture.stage.selection.last();
    if picture.stage.selection.is_empty() && !detail.points {
        return (None, false);
    }
    let mut quads = Quads::default();
    let faces = || picture.faces(group);
    let is_first = |corners: &[u32], corner: u32| corners[0] == corner;
    let mut separate = true;
    if !detail.wires && kind != Element::Face {
        let marked = corners(topology, faces()).filter(|corner| match kind {
            Element::Vertex => {
                let vertex = topology.vertex(*corner);
                selected.vertices.has(vertex) && is_first(topology.vertex_corners(vertex), *corner)
            }
            _ => {
                let edge = topology.edge_of(*corner);
                selected.edges.has(edge) && is_first(topology.edge_corners(edge), *corner)
            }
        });
        separate = marked.count() <= FEW_MARKS;
    }
    if kind == Element::Face || !separate {
        // Of many vertices or edges, show the faces between them.
        let on = |face: u32| {
            let mut corners = topology.mesh.face(face).iter();
            selected.faces.has(face)
                || !separate && corners.all(|corner| selected.vertices.has(corner.vertex))
        };
        if faces().next().is_some() && !detail.wires && faces().all(on) {
            return (None, true);
        }
        for face in faces().filter(|face| on(*face)) {
            quads.face(topology, face);
        }
    }
    for corner in corners(topology, faces()) {
        let edge = topology.edge_of(corner);
        let is_active = active == Some(edge);
        if kind == Element::Edge
            && selected.edges.has(edge)
            && (separate || is_active)
            && is_first(topology.edge_corners(edge), corner)
        {
            let kind = if is_active { ACTIVE_EDGE } else { EDGE };
            quads.edge(topology.edge_points(edge), kind);
        }
        if kind != Element::Vertex {
            continue;
        }
        let vertex = topology.vertex(corner);
        let is_active = active == Some(vertex);
        let is_selected = selected.vertices.has(vertex);
        if (detail.points || is_selected && separate || is_active)
            && is_first(topology.vertex_corners(vertex), corner)
        {
            let kind = match (is_active, is_selected) {
                (true, _) => ACTIVE_POINT,
                (false, true) => SELECTED_POINT,
                (false, false) => POINT,
            };
            quads.point(topology.mesh.position(vertex), kind);
        }
    }
    (quads.finish(), false)
}

fn corners<'a>(
    topology: Topology<'a>,
    faces: impl Iterator<Item = u32> + 'a,
) -> impl Iterator<Item = u32> + 'a {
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
            Mesh::new(PrimitiveTopology::TriangleList, USAGE)
                .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
                .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.others)
                .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.marks)
                .with_inserted_indices(bevy::mesh::Indices::U32(self.indices))
        })
    }
}
