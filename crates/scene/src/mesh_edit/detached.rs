//! The polygon editor's operations on an explicit selection, without a
//! window or input session. Element indices refer to one compact revision.
pub(crate) use super::object::Moved;
use super::{
    object::{self, Published, Source},
    session::{self, Order, Space, Stage},
};
use bevy::prelude::*;
use painting::poly_mesh::{Element, Links, Patched, PolyMesh, Selection, Topology};
pub use pentimento_ipc::{
    ExtrudeAlong, MeshSelectionMode as ModelElement, ModelAction, ModelOperation,
};
use serde::{Deserialize, Serialize};

/// The action name alone, or the operation name with its named parameters.
#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ModelTool {
    Operation(ModelOperation),
    Action(ModelAction),
}

/// Face corners in winding order. Each hard flag refers to the edge to
/// the next corner. UVs are empty on a mesh without a texture layout.
#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Polygon {
    pub vertices: Vec<u32>,
    pub smooth: bool,
    pub hard: Vec<bool>,
    pub uvs: Vec<[f32; 2]>,
}

#[cfg_attr(feature = "agent", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PolygonMesh {
    pub positions: Vec<[f32; 3]>,
    pub edges: Vec<[u32; 2]>,
    pub faces: Vec<Polygon>,
}

pub(crate) fn read(asset: &Mesh) -> Result<PolyMesh, String> {
    let triangles = object::from_asset(asset).ok_or("Choose a triangle mesh to model")?;
    Source::Triangles(triangles).polygons()
}

pub(crate) fn inspect(mesh: &PolyMesh) -> PolygonMesh {
    let links = Links::new(mesh);
    let topology = Topology::new(mesh, &links);
    PolygonMesh {
        positions: mesh
            .vertices()
            .map(|i| mesh.position(i).to_array())
            .collect(),
        edges: topology.edges().map(|i| topology.ends(i)).collect(),
        faces: mesh
            .faces()
            .map(|i| {
                let face = mesh.face(i);
                Polygon {
                    vertices: face.iter().map(|c| c.vertex).collect(),
                    smooth: mesh.smooth(i),
                    hard: face.iter().map(|c| c.hard).collect(),
                    uvs: if mesh.has_uvs() {
                        face.iter().map(|c| c.uv.to_array()).collect()
                    } else {
                        Vec::new()
                    },
                }
            })
            .collect(),
    }
}

fn selection(t: Topology, kind: Element, indices: Option<Vec<u32>>) -> Result<Selection, String> {
    let Some(indices) = indices else {
        return Ok(Selection::all(t, kind));
    };
    let count = match kind {
        Element::Vertex => t.mesh.vertex_count(),
        Element::Edge => t.edge_count(),
        Element::Face => t.mesh.face_count(),
    };
    if let Some(i) = indices.iter().find(|&&i| i as usize >= count) {
        return Err(format!(
            "No {kind:?} at index {i} in this revision. Query polygons again."
        ));
    }
    let mut selected = Selection::of(t, kind, indices.iter().copied());
    if selected.count() != indices.len() {
        return Err("Name each selected element once".into());
    }
    // Remember the two endpoints for MergeAtFirst/Last in linear time.
    if let Some(&first) = indices.first() {
        selected.click(first, true);
    }
    if let Some(&last) = indices.last() {
        selected.click(last, true);
    }
    Ok(selected)
}

pub(crate) struct ResultMesh {
    pub mesh: PolyMesh,
    pub places: Option<Moved>,
}

pub(crate) fn apply(
    mesh: PolyMesh,
    transform: GlobalTransform,
    element: ModelElement,
    indices: Option<Vec<u32>>,
    tool: ModelTool,
    size: Option<(u32, u32)>,
) -> Result<ResultMesh, String> {
    let kind = match element {
        ModelElement::Vertex => Element::Vertex,
        ModelElement::Edge => Element::Edge,
        ModelElement::Face => Element::Face,
    };
    let links = Links::new(&mesh);
    let mut stage = Stage::linked(mesh, links, kind);
    stage.selection = selection(stage.topology(), kind, indices)?;
    let patch = match tool {
        ModelTool::Operation(operation) => {
            let edge = if matches!(operation, ModelOperation::LoopCut { .. }) {
                if kind != Element::Edge || stage.selection.count() != 1 {
                    return Err("Select one edge for a loop cut".into());
                }
                stage.selection.items().next().unwrap()
            } else {
                0
            };
            session::patch(&stage, &Space::new(&transform), Order { operation, edge })
        }
        ModelTool::Action(action) => session::act(&stage, action),
    }
    .map_err(|e| e.to_string())?;
    let done = Patched::new(&stage.mesh, &stage.links, patch).map_err(|e| e.to_string())?;
    let Some((w, h)) = size else {
        return Ok(ResultMesh {
            mesh: done.mesh.compact().into_owned(),
            places: None,
        });
    };
    let (published, moved, problem) = object::fit_texture(done.topology(), (w, h), &stage.mesh);
    if let Some(problem) = problem {
        return Err(problem);
    }
    let (Published::Kept(mesh) | Published::LaidOut(mesh)) = published;
    Ok(ResultMesh {
        mesh: mesh.compact().into_owned(),
        places: moved,
    })
}
