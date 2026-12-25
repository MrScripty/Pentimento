//! The polygons of a scene object and the mesh asset that shows them.

use super::ModelDisplay;
#[cfg(feature = "mesh_painting")]
use crate::uv_layer_scene::PlacedPaint;
use bevy::asset::RenderAssetUsages;
use bevy::math::Affine3A;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::PrimitiveTopology;
use painting::poly_mesh::document::{PolygonDocument, is_shown_by};
use painting::poly_mesh::import::{Triangles, polygons};
#[cfg(feature = "mesh_painting")]
use painting::poly_mesh::layout;
use painting::poly_mesh::shading::{RenderMesh, render};
use painting::poly_mesh::{Links, PolyMesh, Topology};

/// Most triangles of an object that can be modeled. Beyond this every change would
/// take seconds.
pub(super) const MOST_TRIANGLES: usize = 4_000_000;

/// The polygons behind an object's mesh asset, which holds only their triangles.
#[derive(Component, Clone)]
pub struct ModelPolygons {
    pub(super) mesh: PolyMesh,
    /// Contents of the asset made from `mesh`.
    asset: u64,
}

impl ModelPolygons {
    /// The polygons as they were when the asset was made from them.
    #[cfg(all(test, feature = "mesh_painting"))]
    pub(crate) fn mesh(&self) -> &PolyMesh {
        &self.mesh
    }

    /// Give an object the polygons it would be edited with.
    #[cfg(all(test, feature = "mesh_painting"))]
    pub(crate) fn give(world: &mut World, entity: Entity) {
        let mesh = open(world, entity).unwrap();
        let handle = world.get::<Mesh3d>(entity).unwrap().0.clone();
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let own = Self::show(mesh, &mut meshes.get_mut(&handle).unwrap());
        world.entity_mut(entity).insert(own);
    }

    /// The polygons, unless something else changed the asset since.
    pub fn current(&self, asset: &Mesh) -> Option<&PolyMesh> {
        (crate::surface_cache::fingerprint(asset) == self.asset).then_some(&self.mesh)
    }

    /// Give `asset` the triangles of `mesh` and remember the polygons behind them.
    pub fn show(mesh: PolyMesh, asset: &mut Mesh) -> Self {
        let links = Links::new(&mesh);
        let tangents = asset.contains_attribute(Mesh::ATTRIBUTE_TANGENT);
        *asset = to_asset(render(Topology::new(&mesh, &links)), mesh.has_uvs());
        if tangents && let Err(error) = asset.generate_tangents() {
            warn!("No tangents for an edited mesh: {error}");
        }
        let asset = crate::surface_cache::fingerprint(asset);
        Self { mesh, asset }
    }

    pub(crate) fn document(&self) -> PolygonDocument {
        PolygonDocument::new(&self.mesh)
    }

    /// Read saved polygons back, which must be those that `asset` shows.
    pub(crate) fn restore(document: &PolygonDocument, asset: &Mesh) -> Result<Self, String> {
        let mesh = document.restore()?;
        let shown = from_asset(asset).ok_or("a mesh without triangles")?;
        if !is_shown_by(&mesh, &shown) {
            return Err("polygons and triangles that disagree".into());
        }
        Ok(Self {
            mesh,
            asset: crate::surface_cache::fingerprint(asset),
        })
    }
}

pub(super) fn to_asset(shown: RenderMesh, mapped: bool) -> Mesh {
    let usage = RenderAssetUsages::default();
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, usage)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, shown.positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, shown.normals)
        .with_inserted_indices(Indices::U32(shown.indices));
    if mapped {
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, shown.uvs);
    }
    mesh
}

/// The triangles of an asset. Attributes of another kind are left out.
fn from_asset(mesh: &Mesh) -> Option<RenderMesh> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let positions = match mesh.attribute(Mesh::ATTRIBUTE_POSITION)? {
        VertexAttributeValues::Float32x3(positions) => positions.clone(),
        _ => return None,
    };
    let normals = match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
        Some(VertexAttributeValues::Float32x3(normals)) => normals.clone(),
        _ => Vec::new(),
    };
    let uvs = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(uvs)) => uvs.clone(),
        _ => Vec::new(),
    };
    let indices = match mesh.indices() {
        Some(Indices::U16(indices)) => indices.iter().map(|i| *i as u32).collect(),
        Some(Indices::U32(indices)) => indices.clone(),
        None => (0..positions.len() as u32).collect(),
    };
    Some(RenderMesh {
        positions,
        normals,
        uvs,
        indices,
    })
}

/// Size of the shown mesh of an object, or 0 if there is none yet.
pub(super) fn triangles(world: &World, entity: Entity) -> usize {
    let handle = world.get::<Mesh3d>(entity);
    let asset = handle.and_then(|h| world.resource::<Assets<Mesh>>().get(&h.0));
    asset.map_or(0, count)
}

fn count(asset: &Mesh) -> usize {
    asset.indices().map_or(asset.count_vertices(), Indices::len) / 3
}

/// The polygons to edit an object with.
pub(super) fn open(world: &World, entity: Entity) -> Result<PolyMesh, String> {
    let handle = world
        .get::<Mesh3d>(entity)
        .ok_or("Only objects with a surface can be edited.")?;
    let asset = world
        .resource::<Assets<Mesh>>()
        .get(&handle.0)
        .ok_or("The mesh of this object is not loaded yet. Try again in a moment.")?;
    let affine = world
        .get::<GlobalTransform>(entity)
        .map_or(Affine3A::IDENTITY, |t| t.affine());
    if !affine.is_finite() || affine.matrix3.determinant().abs() < 1.0e-12 {
        return Err("This object is scaled to nothing. Give it a size first.".into());
    }
    if world.get::<crate::CanvasPlane>(entity).is_some() {
        return Err("A painting canvas has no shape to edit. Select another object.".into());
    }
    let triangles = count(asset);
    if triangles > MOST_TRIANGLES {
        return Err(format!(
            "This object has {:.1} million triangles, too many for editing single faces. Remesh it to at most {} million first.",
            triangles as f64 / 1.0e6,
            MOST_TRIANGLES / 1_000_000
        ));
    }
    if let Some(known) = world.get::<ModelPolygons>(entity)
        && let Some(mesh) = known.current(asset)
    {
        return Ok(mesh.clone());
    }
    #[cfg(feature = "sculpting")]
    if let Some(sculpt) = world.get::<crate::sculpt_mode::SculptSurface>(entity)
        && let Some(mesh) = sculpt.current(asset).and_then(from_sculpt)
    {
        return Ok(mesh);
    }
    let shown = from_asset(asset).ok_or("This object is not made of triangles.")?;
    polygons(Triangles {
        positions: &shown.positions,
        normals: &shown.normals,
        uvs: &shown.uvs,
        indices: &shown.indices,
    })
    .map_err(|refusal| refusal.to_string())
}

/// The four-sided faces of a remeshed surface, which are not flat, so that they cannot
/// be found from the triangles of its asset. `None` if it has none.
#[cfg(feature = "sculpting")]
fn from_sculpt(sculpt: &sculpting::ChunkedMesh) -> Option<PolyMesh> {
    use painting::poly_mesh::{Corner, NewFace};
    if sculpt.quad_count() == 0 {
        return None;
    }
    let surface = sculpt.surface();
    let polygons = surface.polygons();
    let hard = |vertex: u32| surface.hard.get(vertex as usize).is_some_and(|hard| *hard);
    let face = |corners: &[(u32, Vec2)]| {
        let ends = corners.iter().cycle().skip(1);
        let corner = |(&(vertex, uv), &(next, _)): (&(u32, Vec2), &(u32, Vec2))| Corner {
            vertex,
            uv,
            hard: hard(vertex) && hard(next),
        };
        NewFace {
            corners: corners.iter().zip(ends).map(corner).collect(),
            smooth: true,
        }
    };
    let mapped = !surface.uvs.is_empty();
    let halves = |triangle: usize| {
        let uvs = surface.uvs.get(triangle).copied().unwrap_or_default();
        let corners = surface.triangles[triangle];
        [0, 1, 2].map(|i| (corners[i], uvs[i]))
    };
    let mut of_polygon = vec![[usize::MAX; 2]; polygons.faces.len()];
    for (triangle, &polygon) in polygons.of_triangle.iter().enumerate() {
        let own = &mut of_polygon[polygon as usize];
        own[usize::from(own[0] != usize::MAX)] = triangle;
    }
    let mut faces = Vec::with_capacity(polygons.faces.len());
    for (corners, triangles) in polygons.faces.iter().zip(of_polygon) {
        let first = halves(triangles[0]);
        if triangles[1] == usize::MAX {
            faces.push(face(&first));
            continue;
        }
        let second = halves(triangles[1]);
        let places = corners.map(|vertex| {
            let mut own = first.iter().chain(&second).filter(|(v, _)| *v == vertex);
            let place = *own.next()?;
            own.all(|other| *other == place).then_some(place)
        });
        match places {
            [Some(a), Some(b), Some(c), Some(d)] => faces.push(face(&[a, b, c, d])),
            // The texture is cut between the halves, so they are faces of their own.
            _ => faces.extend([face(&first), face(&second)]),
        }
    }
    PolyMesh::from_faces(surface.positions, faces, mapped).ok()
}

/// Give a modeled object texture coordinates in which every face has its own texels.
/// `None` if the object has no polygons of its own.
#[cfg(feature = "mesh_painting")]
pub(crate) fn lay_out(
    world: &mut World,
    entity: Entity,
    (width, height): (u32, u32),
) -> Option<Result<(), String>> {
    let handle = &world.get::<Mesh3d>(entity)?.0;
    let asset = world.resource::<Assets<Mesh>>().get(handle)?;
    let mesh = world.get::<ModelPolygons>(entity)?.current(asset)?;
    let links = Links::new(mesh);
    let Some(uvs) = layout::fresh(Topology::new(mesh, &links), width, height) else {
        let message = "This object's geometry is too fragmented to unwrap for painting.";
        return Some(Err(message.into()));
    };
    let mesh = mesh.with_uvs(uvs.into_iter());
    let mut asset = asset.clone();
    // They describe the previous directions of the texture.
    asset.remove_attribute(Mesh::ATTRIBUTE_TANGENT);
    let polygons = ModelPolygons::show(mesh, &mut asset);
    let handle = world.resource_mut::<Assets<Mesh>>().add(asset);
    world.entity_mut(entity).insert((Mesh3d(handle), polygons));
    Some(Ok(()))
}

/// What publishing did to the texture coordinates.
pub(super) enum Published {
    /// They are as they were, or only new faces got some.
    Kept(PolyMesh),
    /// The whole object was laid out again, so earlier states no longer match its
    /// texture.
    LaidOut(PolyMesh),
}

/// Write edited polygons to the asset of their object. Its texture follows if faces
/// need new room on it.
pub(super) fn publish(
    world: &mut World,
    entity: Entity,
    mesh: &PolyMesh,
) -> Result<Published, String> {
    let handle = world
        .get::<Mesh3d>(entity)
        .ok_or("The edited object is gone.")?
        .0
        .clone();
    #[cfg(feature = "mesh_painting")]
    let result = fit_texture(world, entity, &handle, mesh);
    #[cfg(not(feature = "mesh_painting"))]
    let result = Published::Kept(mesh.clone());
    let (Published::Kept(mesh) | Published::LaidOut(mesh)) = &result;
    // Another object may show the same asset and must not change with this one.
    let mut others = world.query_filtered::<(Entity, &Mesh3d), Without<ModelDisplay>>();
    let shared = others
        .iter(world)
        .any(|(other, shown)| other != entity && shown.0 == handle && !is_mirror(world, other));
    let mut meshes = world.resource_mut::<Assets<Mesh>>();
    let mut asset = meshes
        .get(&handle)
        .ok_or("The mesh of this object is gone.")?
        .clone();
    let polygons = ModelPolygons::show(mesh.clone(), &mut asset);
    if shared {
        let own = meshes.add(asset);
        world.entity_mut(entity).insert(Mesh3d(own));
    } else {
        meshes
            .insert(handle.id(), asset)
            .map_err(|error| error.to_string())?;
    }
    let mut object = world.entity_mut(entity);
    object.insert(polygons);
    #[cfg(feature = "sculpting")]
    let sculpt = object.take::<crate::sculpt_mode::SculptSurface>();
    // Bounds follow the asset again.
    object.remove::<bevy::camera::primitives::Aabb>();
    #[cfg(feature = "sculpting")]
    if sculpt.is_some_and(|surface| surface.mesh().level_count() > 1) {
        super::fail(
            world,
            "sculpt_levels_removed",
            "Editing the mesh removed the sculpting levels of this object. It keeps its present shape.",
        );
    }
    Ok(result)
}

fn is_mirror(world: &World, entity: Entity) -> bool {
    world
        .get::<crate::outline::IdBufferMirror>(entity)
        .is_some()
}

/// Give faces without a place on the texture one, and move the paint along.
/// `handle` still has the surface from before.
#[cfg(feature = "mesh_painting")]
fn fit_texture(
    world: &mut World,
    entity: Entity,
    handle: &Handle<Mesh>,
    mesh: &PolyMesh,
) -> Published {
    let Some(size) = crate::uv_layer_scene::texture_size(world, entity) else {
        return Published::Kept(mesh.clone());
    };
    let before = world.resource::<Assets<Mesh>>().get(handle);
    let before = before.and_then(crate::surface_cache::build);
    let paintable = |surface: &painting::SurfaceMesh| {
        painting::unwrap::uvs_are_paintable(surface, size.0, size.1)
    };
    // Layouts that share texels on purpose, such as tiles, stay as they are.
    if !mesh.has_uvs() || !before.is_some_and(|surface| paintable(&surface)) {
        return Published::Kept(mesh.clone());
    }
    let links = Links::new(mesh);
    match move_paint(world, entity, Topology::new(mesh, &links), size) {
        Ok(published) => published,
        // The shape is worth more than the texture of its new faces, which show the
        // color beside them instead.
        Err(problem) => {
            super::fail(world, "mesh_edit", problem);
            Published::Kept(mesh.clone())
        }
    }
}

#[cfg(feature = "mesh_painting")]
fn move_paint(
    world: &mut World,
    entity: Entity,
    topology: Topology,
    size: (u32, u32),
) -> Result<Published, String> {
    let mesh = topology.mesh;
    let kept = layout::complete(topology, size.0, size.1);
    let whole = kept.is_none();
    let uvs = kept
        .or_else(|| layout::fresh(topology, size.0, size.1))
        .ok_or("The new faces have no room on the texture of this object, so painting them does not work. Choose a larger texture and edit the object again.")?;
    let laid_out = mesh.with_uvs(uvs.iter().copied());
    if laid_out == *mesh {
        return Ok(Published::Kept(laid_out));
    }
    let places = layout::places(topology, &uvs, size, !whole)
        .ok_or("The texture of this object cannot follow its new faces.")?;
    let paint = PlacedPaint::take(world, entity)?;
    paint.carried(world, size, &places)?.put(world, entity)?;
    Ok(if whole {
        Published::LaidOut(laid_out)
    } else {
        Published::Kept(laid_out)
    })
}
