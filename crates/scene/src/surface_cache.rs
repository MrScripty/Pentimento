//! Shared geometry acceleration for picking, painting and projection.
//!
//! Entries follow mesh contents, not change ticks alone: Bevy marks the whole
//! mesh collection changed when any mesh is touched, and rebuilding every
//! object's hierarchy for that would stall unrelated tools. Even comparing contents takes
//! a while with millions of triangles, so messages that name what changed spare it where
//! they can.

use crate::asset_changes::{self, Changes};
use bevy::ecs::change_detection::Tick;
use bevy::mesh::{Indices, MeshVertexAttribute, VertexAttributeValues};
use bevy::prelude::*;
use bevy::render::render_resource::{Face, PrimitiveTopology};
use painting::{FaceSides, MeshHit, SurfaceAtlas, SurfaceHit, SurfaceMesh, SurfacePoint};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

/// Mesh assets borrowed from a system parameter or directly from the world.
pub trait MeshAssets: DetectChanges + std::ops::Deref<Target = Assets<Mesh>> {}
impl<T: DetectChanges + std::ops::Deref<Target = Assets<Mesh>>> MeshAssets for T {}

struct Entry {
    checked: Tick,
    /// No message has named the mesh since it was last looked at.
    is_quiet: bool,
    fingerprint: u64,
    /// Whether paint can be stored and saved with the mesh, once somebody asked.
    takes_paint: Option<bool>,
    /// Built on first use; sculpting changes contents far more often than
    /// anything here needs the hierarchy.
    surface: Option<Option<Arc<SurfaceMesh>>>,
    atlases: Vec<Arc<SurfaceAtlas>>,
    /// A thread that makes the surface and a layout.
    making: Option<Making>,
}

/// A surface and a layout for painting it, as far as the mesh allows them.
type Made = (Option<Arc<SurfaceMesh>>, Option<Arc<SurfaceAtlas>>);
pub(crate) type Making = Mutex<Receiver<Made>>;

/// Corners of triangles from which on a surface is made on a thread of its own.
const LARGE: usize = 600_000;

impl Entry {
    fn new(checked: Tick, fingerprint: u64) -> Self {
        Self {
            checked,
            is_quiet: true,
            fingerprint,
            takes_paint: None,
            surface: None,
            atlases: Vec::new(),
            making: None,
        }
    }
    /// Take what a thread has made, if it is done or `wait` is true.
    fn receive(&mut self, wait: bool) {
        let Some(making) = &mut self.making else {
            return;
        };
        let result = making.get_mut().unwrap_or_else(|e| e.into_inner());
        let made = match wait {
            true => result.recv().ok(),
            false => match result.try_recv() {
                Err(TryRecvError::Empty) => return,
                made => made.ok(),
            },
        };
        self.making = None;
        if self.surface.is_none() {
            let (surface, atlas) = made.unwrap_or_default();
            self.surface = Some(surface);
            self.atlases.extend(atlas);
        }
    }
}

#[derive(Resource, Default)]
pub struct SurfaceCache {
    entries: HashMap<AssetId<Mesh>, Entry>,
    pruned: Option<Tick>,
}

impl SurfaceCache {
    /// Welded surface of a mesh asset, or `None` when it is not a usable triangle list.
    pub fn surface(
        &mut self,
        meshes: &impl MeshAssets,
        id: AssetId<Mesh>,
    ) -> Option<Arc<SurfaceMesh>> {
        let entry = self.entry(meshes, id)?;
        entry.receive(true);
        entry
            .surface
            .get_or_insert_with(|| build(meshes.get(id).expect("checked mesh asset")))
            .clone()
    }

    /// Identity of a mesh's current geometry and UVs.
    pub fn contents(&mut self, meshes: &impl MeshAssets, id: AssetId<Mesh>) -> Option<u64> {
        Some(self.entry(meshes, id)?.fingerprint)
    }

    /// Whether a mesh has texture coordinates and can be saved in a project.
    pub(crate) fn takes_paint(&mut self, meshes: &impl MeshAssets, id: AssetId<Mesh>) -> bool {
        let Some(entry) = self.entry(meshes, id) else {
            return false;
        };
        *entry.takes_paint.get_or_insert_with(|| {
            let mesh = meshes.get(id).expect("checked mesh asset");
            crate::project_assets::MeshDocument::check(mesh) == Ok(true)
        })
    }

    /// Texel layout for painting this mesh into an atlas of the given size.
    pub fn atlas(
        &mut self,
        meshes: &impl MeshAssets,
        id: AssetId<Mesh>,
        (width, height): (u32, u32),
    ) -> Option<Arc<SurfaceAtlas>> {
        let surface = self.surface(meshes, id)?;
        let entry = self.entry(meshes, id)?;
        if let Some(atlas) = entry
            .atlases
            .iter()
            .find(|a| a.dimensions() == (width, height))
        {
            return Some(atlas.clone());
        }
        let atlas = Arc::new(SurfaceAtlas::new(surface, width, height)?);
        entry.atlases.push(atlas.clone());
        Some(atlas)
    }

    /// The layout for a texture size. For a large mesh a thread makes it, and until then
    /// there is none.
    pub fn atlas_soon(
        &mut self,
        meshes: &impl MeshAssets,
        id: AssetId<Mesh>,
        size: (u32, u32),
    ) -> Option<Arc<SurfaceAtlas>> {
        let mesh = meshes.get(id)?;
        let entry = self.entry(meshes, id)?;
        entry.receive(false);
        if entry.surface.is_none() && is_large(mesh) {
            if entry.making.is_none() {
                entry.making = make(mesh, size);
            }
            if entry.making.is_some() {
                return None;
            }
        }
        self.atlas(meshes, id, size)
    }

    /// Whether a thread makes the surface of this mesh.
    pub fn is_making(&self, id: AssetId<Mesh>) -> bool {
        self.entries.get(&id).is_some_and(|e| e.making.is_some())
    }

    /// The layout for a texture size, if nothing has to be built for it.
    pub fn known_atlas(
        &mut self,
        meshes: &impl MeshAssets,
        id: AssetId<Mesh>,
        size: (u32, u32),
    ) -> Option<Arc<SurfaceAtlas>> {
        let entry = self.entry(meshes, id)?;
        entry.receive(false);
        let atlases = &entry.atlases;
        atlases.iter().find(|a| a.dimensions() == size).cloned()
    }

    /// A mesh was just changed and has these contents now. A thread may make its surface.
    #[cfg(feature = "mesh_editing")]
    pub(crate) fn changed(
        &mut self,
        meshes: &impl MeshAssets,
        id: AssetId<Mesh>,
        contents: u64,
        making: Option<Making>,
    ) {
        let mut entry = Entry::new(meshes.last_changed(), contents);
        entry.making = making;
        let before = self.entries.insert(id, entry);
        crate::background::discard(before);
    }

    /// Keep a surface and layout that were built elsewhere, if the mesh still has
    /// the contents they were built from.
    pub fn adopt(
        &mut self,
        id: AssetId<Mesh>,
        contents: u64,
        surface: Arc<SurfaceMesh>,
        atlas: Arc<SurfaceAtlas>,
    ) {
        let entry = self.entries.get_mut(&id);
        if let Some(entry) = entry.filter(|e| e.fingerprint == contents && e.surface.is_none()) {
            entry.surface = Some(Some(surface));
            entry.atlases.push(atlas);
        }
    }

    /// Take a surface and layout that were built elsewhere for contents that a mesh has
    /// just got.
    #[cfg(feature = "sculpting")]
    pub fn replace(
        &mut self,
        meshes: &impl MeshAssets,
        id: AssetId<Mesh>,
        contents: u64,
        surface: Arc<SurfaceMesh>,
        atlas: Arc<SurfaceAtlas>,
    ) {
        let mut entry = Entry::new(meshes.last_changed(), contents);
        entry.surface = Some(Some(surface));
        entry.atlases.push(atlas);
        let before = self.entries.insert(id, entry);
        crate::background::discard(before);
    }

    fn entry(&mut self, meshes: &impl MeshAssets, id: AssetId<Mesh>) -> Option<&mut Entry> {
        let tick = meshes.last_changed();
        if self.pruned != Some(tick) {
            self.entries.retain(|id, _| meshes.contains(*id));
            self.pruned = Some(tick);
        }
        let mesh = meshes.get(id)?;
        let new = || Entry::new(tick, fingerprint(mesh));
        let entry = self.entries.entry(id).or_insert_with(new);
        if entry.checked != tick {
            entry.checked = tick;
            entry.is_quiet = true;
            // The fingerprint leaves out some lists that matter for this.
            entry.takes_paint = None;
            let current = fingerprint(mesh);
            if entry.fingerprint != current {
                *entry = Entry::new(tick, current);
            }
        }
        Some(entry)
    }

    /// Spare the meshes a look whose contents are known to be the same. `tick` is the
    /// last change of the store.
    fn settle(&mut self, changes: &mut Changes<Mesh>, tick: Tick) {
        for (id, entry) in &mut self.entries {
            entry.is_quiet &= !changes.contains(*id);
            if entry.is_quiet && changes.are_told(tick) {
                entry.checked = tick;
            }
        }
        changes.forget();
    }
}

/// Learn from the messages of each frame which meshes changed.
pub(crate) fn follow_changes(app: &mut App) {
    asset_changes::follow::<Mesh>(app);
    let ready = resource_exists::<Assets<Mesh>>;
    app.add_systems(
        PreUpdate,
        settle
            .after(asset_changes::drop_unused::<Mesh>)
            .run_if(ready),
    )
    .add_systems(
        PostUpdate,
        settle.after(asset_changes::listen::<Mesh>).run_if(ready),
    );
}

fn settle(
    meshes: Res<Assets<Mesh>>,
    mut changes: ResMut<Changes<Mesh>>,
    mut cache: ResMut<SurfaceCache>,
) {
    cache.settle(&mut changes, meshes.last_changed());
}

/// Whether the surface of this mesh takes too long to be made within a frame.
pub(crate) fn is_large(mesh: &Mesh) -> bool {
    mesh.indices().map_or(mesh.count_vertices(), Indices::len) > LARGE
}

/// A copy with only what a surface is made from.
pub(crate) fn bare(mesh: &Mesh) -> Mesh {
    let mut copy = Mesh::new(mesh.primitive_topology(), mesh.asset_usage);
    for attribute in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_UV_0] {
        match mesh.attribute(attribute) {
            Some(VertexAttributeValues::Float32x3(values)) => {
                copy.insert_attribute(attribute, copied(values));
            }
            Some(VertexAttributeValues::Float32x2(values)) => {
                copy.insert_attribute(attribute, copied(values));
            }
            _ => {}
        }
    }
    match mesh.indices() {
        Some(Indices::U32(indices)) => copy.insert_indices(Indices::U32(copied(indices))),
        Some(indices) => copy.insert_indices(indices.clone()),
        None => {}
    }
    copy
}

/// Let a thread make the surface of a mesh and its layout. `None` if there is no thread.
pub(crate) fn make(mesh: &Mesh, (width, height): (u32, u32)) -> Option<Making> {
    // This copy costs a part of a frame.
    let copy = bare(mesh);
    let (sender, result) = channel();
    let work = move || {
        let surface = build(&copy);
        drop(copy);
        let atlas = surface.clone();
        let atlas = atlas.and_then(|surface| SurfaceAtlas::new(surface, width, height));
        // Nobody listens any more if the mesh changed meanwhile.
        let _ = sender.send((surface, atlas.map(Arc::new)));
    };
    crate::background::start("painted surface", work)
        .ok()
        .map(|_| Mutex::new(result))
}

pub(crate) fn build(mesh: &Mesh) -> Option<Arc<SurfaceMesh>> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let Some(VertexAttributeValues::Float32x3(positions)) =
        mesh.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return None;
    };
    let uvs = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(uvs)) if uvs.len() == positions.len() => &uvs[..],
        _ => &[],
    };
    match mesh.indices() {
        Some(Indices::U16(i)) => SurfaceMesh::new(positions, uvs, i.iter().map(|i| *i as u32)),
        Some(Indices::U32(i)) => SurfaceMesh::new(positions, uvs, i.iter().copied()),
        None => SurfaceMesh::new(positions, uvs, 0..positions.len() as u32),
    }
    .ok()
    .map(Arc::new)
}

/// A copy of a list that may be long, made by all threads.
pub(crate) fn copied<T: Copy + Send + Sync>(values: &[T]) -> Vec<T> {
    values.par_iter().copied().collect()
}

/// What sculpting reads of a mesh.
#[cfg(feature = "sculpting")]
pub(crate) fn copy_of(mesh: &Mesh) -> Mesh {
    let mut copy = Mesh::new(mesh.primitive_topology(), mesh.asset_usage);
    for attribute in [Mesh::ATTRIBUTE_POSITION, Mesh::ATTRIBUTE_NORMAL] {
        if let Some(VertexAttributeValues::Float32x3(values)) = mesh.attribute(attribute) {
            copy.insert_attribute(attribute, copied(values));
        }
    }
    if let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        copy.insert_attribute(Mesh::ATTRIBUTE_UV_0, copied(uvs));
    }
    match mesh.indices() {
        Some(Indices::U16(indices)) => copy.insert_indices(Indices::U16(indices.clone())),
        Some(Indices::U32(indices)) => copy.insert_indices(Indices::U32(copied(indices))),
        None => {}
    }
    copy
}

/// Where the contents of a mesh lie in memory, and how many triangles they have.
/// Contents that are made anew lie elsewhere, so this tells them apart at once.
pub(crate) fn place_of(mesh: &Mesh) -> [usize; 4] {
    let place = |attribute| {
        let values = mesh.attribute(attribute);
        values.map_or(0, |values| values.get_bytes().as_ptr() as usize)
    };
    let corners = mesh.indices().map_or(mesh.count_vertices(), Indices::len);
    [
        place(Mesh::ATTRIBUTE_POSITION),
        place(Mesh::ATTRIBUTE_NORMAL),
        place(Mesh::ATTRIBUTE_UV_0),
        corners / 3,
    ]
}

/// Bytes that the data of a mesh takes.
pub(crate) fn size(mesh: &Mesh) -> u64 {
    let indices = match mesh.indices() {
        Some(Indices::U16(indices)) => indices.len() * 2,
        Some(Indices::U32(indices)) => indices.len() * 4,
        None => 0,
    };
    mesh.count_vertices() as u64 * mesh.get_vertex_size() + indices as u64
}

/// Bytes that a thread hashes at a time.
const HASH_BLOCK: usize = 1 << 20;

/// Hash of a mesh's geometry, normals and UVs. It is only compared within a session.
pub(crate) fn fingerprint(mesh: &Mesh) -> u64 {
    let mut hash = mesh.primitive_topology() as u64;
    for attribute in [
        Mesh::ATTRIBUTE_POSITION,
        Mesh::ATTRIBUTE_NORMAL,
        Mesh::ATTRIBUTE_UV_0,
    ] {
        hash = with_attribute(hash, mesh, attribute);
    }
    with_indices(hash, mesh)
}

pub(crate) fn with_attribute(hash: u64, mesh: &Mesh, attribute: MeshVertexAttribute) -> u64 {
    let hash = mix(hash, 1);
    match mesh.attribute(attribute) {
        Some(values) => with_bytes(hash, values.get_bytes()),
        None => hash,
    }
}

pub(crate) fn with_indices(hash: u64, mesh: &Mesh) -> u64 {
    match mesh.indices() {
        Some(Indices::U16(i)) => with_bytes(mix(hash, 2), bytemuck::cast_slice(i)),
        Some(Indices::U32(i)) => with_bytes(mix(hash, 4), bytemuck::cast_slice(i)),
        None => hash,
    }
}

pub(crate) fn mix(hash: u64, word: u64) -> u64 {
    (hash.rotate_left(23) ^ word).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// Several threads read long lists.
pub(crate) fn with_bytes(hash: u64, data: &[u8]) -> u64 {
    fn block(data: &[u8]) -> u64 {
        let mut hash = 0;
        let mut chunks = data.chunks_exact(8);
        for chunk in &mut chunks {
            hash = mix(hash, u64::from_le_bytes(chunk.try_into().unwrap()));
        }
        for byte in chunks.remainder() {
            hash = mix(hash, *byte as u64);
        }
        hash
    }
    let hash = mix(hash, data.len() as u64);
    if data.len() <= HASH_BLOCK {
        return mix(hash, block(data));
    }
    let blocks: Vec<u64> = data.par_chunks(HASH_BLOCK).map(block).collect();
    blocks.into_iter().fold(hash, mix)
}

/// Visible sides under a material's culling, corrected for mirrored transforms.
pub(crate) fn visible_sides(cull: Option<Face>, transform: &GlobalTransform) -> FaceSides {
    let mirrored = transform.affine().matrix3.determinant() < 0.0;
    match (cull, mirrored) {
        (None, _) => FaceSides::Both,
        (Some(Face::Back), false) | (Some(Face::Front), true) => FaceSides::Front,
        (Some(Face::Front), false) | (Some(Face::Back), true) => FaceSides::Back,
    }
}

/// Nearest surface hit of a world ray; `t` is the distance along that ray.
pub(crate) fn raycast_world(
    surface: &SurfaceMesh,
    transform: &GlobalTransform,
    ray: &Ray3d,
    sides: FaceSides,
) -> Option<SurfaceHit> {
    let affine = transform.affine();
    let determinant = affine.matrix3.determinant();
    if !determinant.is_finite() || determinant == 0.0 {
        return None;
    }
    let inverse = affine.inverse();
    surface.raycast(
        inverse.transform_point3(ray.origin),
        inverse.transform_vector3(*ray.direction),
        f32::INFINITY,
        sides,
    )
}

/// Interpolated world-space description of a surface point.
pub(crate) fn describe_hit(
    mesh: &Mesh,
    surface: &SurfaceMesh,
    transform: &GlobalTransform,
    point: &SurfacePoint,
) -> MeshHit {
    let affine = transform.affine();
    let linear = Mat3::from(affine.matrix3);
    let corners = surface.render_corners(point.face).map(|i| i as usize);
    let weights = point.barycentric;
    let face_normal = {
        let p = surface.face_positions(point.face);
        (p[1] - p[0]).cross(p[2] - p[0]).normalize_or(Vec3::Y)
    };
    let local_normal = match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
        Some(VertexAttributeValues::Float32x3(n)) if corners.iter().all(|c| *c < n.len()) => {
            (Vec3::from(n[corners[0]]) * weights.x
                + Vec3::from(n[corners[1]]) * weights.y
                + Vec3::from(n[corners[2]]) * weights.z)
                .normalize_or(face_normal)
        }
        _ => face_normal,
    };
    let normal = (linear.inverse().transpose() * local_normal).normalize_or(Vec3::Y);
    let (tangent, bitangent, _) = painting::projection::build_tangent_space(normal, None);
    MeshHit {
        world_pos: affine.transform_point3(point.position),
        face_id: point.face,
        barycentric: weights,
        normal,
        tangent,
        bitangent,
        uv: surface.uv(point),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> (World, Handle<Mesh>) {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<SurfaceCache>();
        let handle = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(1.0, 1.0, 1.0));
        (world, handle)
    }
    fn surface(world: &mut World, handle: &Handle<Mesh>) -> Arc<SurfaceMesh> {
        world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
            cache
                .surface(&world.resource_ref::<Assets<Mesh>>(), handle.id())
                .unwrap()
        })
    }

    #[test]
    fn a_thread_makes_the_surface_of_a_large_mesh() {
        let (mut world, _) = world();
        let mesh = Plane3d::default().mesh().subdivisions(400).build();
        assert!(is_large(&mesh));
        let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
        let soon = |world: &mut World| {
            world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
                let meshes = world.resource_ref::<Assets<Mesh>>();
                cache.atlas_soon(&meshes, handle.id(), (64, 64))
            })
        };
        assert!(soon(&mut world).is_none());
        // Whoever cannot wait gets the same one.
        let now = surface(&mut world, &handle);
        assert_eq!(now.face_count(), 2 * 401 * 401);
        let atlas = soon(&mut world).unwrap();
        assert!(Arc::ptr_eq(atlas.mesh(), &now));
    }

    #[test]
    fn unrelated_mesh_edits_keep_the_hierarchy_and_real_edits_replace_it() {
        let (mut world, handle) = world();
        let first = surface(&mut world, &handle);
        world.increment_change_tick();
        let other = world
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::new(2.0, 2.0, 2.0));
        assert!(Arc::ptr_eq(&first, &surface(&mut world, &handle)));
        world.increment_change_tick();
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let mut mesh = meshes.get_mut(&handle).unwrap();
        let Some(VertexAttributeValues::Float32x3(p)) =
            mesh.attribute_mut(Mesh::ATTRIBUTE_POSITION)
        else {
            unreachable!()
        };
        p.iter_mut().for_each(|p| p[1] += 3.0);
        drop(mesh);
        let moved = surface(&mut world, &handle);
        assert!(!Arc::ptr_eq(&first, &moved));
        assert!((moved.bounds().0.y - 2.5).abs() < 1e-5);
        world.increment_change_tick();
        world.resource_mut::<Assets<Mesh>>().remove(&handle);
        surface(&mut world, &other);
        assert_eq!(world.resource::<SurfaceCache>().entries.len(), 1);
    }

    #[test]
    fn world_ray_parameter_is_distance_under_scale_and_mirroring() {
        let (mut world, handle) = world();
        let surface = surface(&mut world, &handle);
        let ray = Ray3d::new(Vec3::new(0.0, 0.0, 10.0), Dir3::NEG_Z);
        // Mirroring reverses the winding the renderer culls by, so back-face
        // culling shows the far wall of a mirrored closed object.
        for (scale, distance) in [
            (Vec3::new(1.0, 1.0, 4.0), 8.0),
            (Vec3::new(-1.0, 1.0, 4.0), 12.0),
        ] {
            let transform = GlobalTransform::from(Transform::from_scale(scale));
            let sides = visible_sides(Some(Face::Back), &transform);
            let hit = raycast_world(&surface, &transform, &ray, sides).unwrap();
            assert!((hit.t - distance).abs() < 1e-4, "{scale}: {}", hit.t);
            let mesh = world.resource::<Assets<Mesh>>().get(&handle).unwrap();
            let hit = describe_hit(mesh, &surface, &transform, &hit.point);
            assert!((hit.normal.z.abs() - 1.0).abs() < 1e-4, "{}", hit.normal);
            assert!((hit.world_pos.z - (10.0 - distance)).abs() < 1e-4);
        }
    }
}
