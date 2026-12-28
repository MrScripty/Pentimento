//! Which canvas pixels each atlas texel shows, seen through the paint camera.
//!
//! The mapping depends only on the view and the geometry, so painting reuses it.
//! Samples are grouped by canvas tile: a brush stroke re-reads just the texels
//! that look at the pixels it changed.

use bevy::prelude::*;
use painting::{FaceSides, SurfaceAtlas, SurfaceMesh};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Edge of the canvas tiles used to find affected samples.
pub(crate) const SOURCE_TILE: u32 = painting::constants::DEFAULT_TILE_SIZE;
/// Widest canvas footprint averaged for one texel, in pixels.
const MAX_REACH: f32 = 6.0;
/// Cosine of the viewing angle over which projection fades out. Closer to
/// edge-on, one canvas pixel would smear over many times its width.
const GRAZING: (f32, f32) = (0.03, 0.1);
/// Limits on where a coarse curved surface starts to lose paint as it turns away.
const TURNING: (f32, f32) = (0.5, 0.75);
const BAND: u32 = 16;

#[derive(Clone, PartialEq)]
pub(crate) struct ProjectionContext {
    pub camera: Vec3,
    pub invert_culling: bool,
    pub world_to_canvas: Mat4,
    pub size: Vec2,
    pub resolution: UVec2,
}

impl ProjectionContext {
    /// Canvas position in pixels, from the top-left corner, seen through a world
    /// point. Points off the canvas or between it and the camera have none.
    pub fn source_position(&self, point: Vec3) -> Option<Vec2> {
        let pixel = self.project(point)?;
        (pixel.min_element() >= 0.0
            && pixel.x < self.resolution.x as f32
            && pixel.y < self.resolution.y as f32)
            .then_some(pixel)
    }

    fn project(&self, point: Vec3) -> Option<Vec2> {
        if self.resolution.min_element() == 0 || self.size.min_element() <= 0.0 {
            return None;
        }
        let origin = self.world_to_canvas.transform_point3(self.camera);
        let direction = self.world_to_canvas.transform_point3(point) - origin;
        if direction.z.abs() < 1e-8 {
            return None;
        }
        let t = -origin.z / direction.z;
        if t <= 0.0 || t > 1.00001 {
            return None;
        }
        let local = origin + direction * t;
        let pixel = Vec2::new(
            local.x / self.size.x + 0.5,
            // Row zero is the top of the canvas, as in mesh UV0.
            0.5 - local.y / self.size.y,
        ) * self.resolution.as_vec2();
        pixel.is_finite().then_some(pixel)
    }
}

/// Scene geometry taking part in a projection.
pub(crate) struct ProjectionMesh {
    pub entity: Entity,
    pub surface: Arc<SurfaceMesh>,
    pub transform: GlobalTransform,
    /// Sides drawn by the material; hidden sides neither receive nor occlude.
    pub sides: FaceSides,
    /// Atlas receiving paint. Other meshes only occlude.
    pub receiver: Option<Receiver>,
}
pub(crate) struct Receiver {
    pub resolution: (u32, u32),
    pub atlas: Option<Arc<SurfaceAtlas>>,
}

#[derive(Clone, Copy)]
struct Sample {
    texel: u32,
    position: Vec2,
    /// Half-widths of the tent filter in canvas pixels.
    reach: Vec2,
    weight: f32,
}

/// Samples of one receiver ordered by the canvas tile under their center.
pub(crate) struct ReceiverMapping {
    pub resolution: (u32, u32),
    samples: Vec<Sample>,
    tile_start: Vec<u32>,
}

impl ReceiverMapping {
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.samples.len()
    }
}

pub(crate) struct ProjectionMapping {
    source: UVec2,
    tiles: UVec2,
    pub receivers: HashMap<Entity, ReceiverMapping>,
}

/// Check the whole pass before changing the first receiver. Mapping retains
/// samples and one RGBA layer per texel, plus one scratch copy for sorting.
pub(crate) fn check_room(
    source: UVec2,
    sizes: impl IntoIterator<Item = (u32, u32)>,
) -> Result<(), String> {
    if !painting::valid_extent(source.x, source.y) {
        return Err("The projection canvas exceeds texel indexing or address space.".into());
    }
    let mut bytes = u64::from(source.x) * u64::from(source.y) * 16;
    let mut scratch = 0;
    for (w, h) in sizes {
        if !painting::valid_extent(w, h) {
            return Err(format!(
                "The projection atlas {w} × {h} exceeds texel indexing or address space."
            ));
        }
        let texels = u64::from(w) * u64::from(h);
        let samples = texels * size_of::<Sample>() as u64;
        bytes = bytes.saturating_add(samples).saturating_add(texels * 16);
        scratch = scratch.max(samples);
    }
    painting::memory::room_for(bytes.saturating_add(scratch))
        .map_err(|error| format!("Cannot map the canvas to these objects. {error}"))
}

impl ProjectionMapping {
    /// Every projected texel of a receiver.
    pub fn all(&self, entity: Entity, pixels: &[[f32; 4]], mut set: impl FnMut(u32, [f32; 4])) {
        let Some(receiver) = self.receivers.get(&entity) else {
            return;
        };
        for sample in &receiver.samples {
            set(sample.texel, self.read(sample, pixels));
        }
    }

    /// Texels whose filter can reach one of the changed canvas tiles.
    pub fn changed(
        &self,
        entity: Entity,
        pixels: &[[f32; 4]],
        tiles: &[UVec2],
        mut set: impl FnMut(u32, [f32; 4]),
    ) {
        let Some(receiver) = self.receivers.get(&entity) else {
            return;
        };
        let mut near = std::collections::BTreeSet::new();
        for tile in tiles {
            for y in tile.y.saturating_sub(1)..=(tile.y + 1).min(self.tiles.y - 1) {
                for x in tile.x.saturating_sub(1)..=(tile.x + 1).min(self.tiles.x - 1) {
                    near.insert((y, x));
                }
            }
        }
        for (y, x) in near {
            let index = (y * self.tiles.x + x) as usize;
            let range =
                receiver.tile_start[index] as usize..receiver.tile_start[index + 1] as usize;
            for sample in &receiver.samples[range] {
                let min = (sample.position - sample.reach - 1.0).max(Vec2::ZERO);
                let max = sample.position + sample.reach + 1.0;
                let reaches = tiles.iter().any(|tile| {
                    let low = (*tile * SOURCE_TILE).as_vec2();
                    let high = low + SOURCE_TILE as f32;
                    min.cmple(high).all() && max.cmpge(low).all()
                });
                if reaches {
                    set(sample.texel, self.read(sample, pixels));
                }
            }
        }
    }

    /// Tent-filtered canvas color, in associated alpha so that transparent
    /// neighbors never tint an edge.
    fn read(&self, sample: &Sample, pixels: &[[f32; 4]]) -> [f32; 4] {
        let size = self.source.as_ivec2();
        let center = sample.position - 0.5;
        let low = (center - sample.reach).ceil().as_ivec2();
        let high = (center + sample.reach).floor().as_ivec2();
        let mut sum = Vec4::ZERO;
        let mut total = 0.0;
        for y in low.y..=high.y {
            let wy = 1.0 - (y as f32 - center.y).abs() / sample.reach.y;
            let row = y.clamp(0, size.y - 1) as usize * self.source.x as usize;
            for x in low.x..=high.x {
                let weight = wy * (1.0 - (x as f32 - center.x).abs() / sample.reach.x);
                if weight > 0.0 {
                    let pixel = pixels[row + x.clamp(0, size.x - 1) as usize];
                    // Hidden RGB under zero alpha carries no light.
                    if pixel[3] > 0.0 {
                        sum += Vec4::from(pixel) * weight;
                    }
                    total += weight;
                }
            }
        }
        if total <= 0.0 {
            return [0.0; 4];
        }
        let color = sum * (sample.weight / total);
        // Rounding must not break the associated-alpha invariant.
        let alpha = color.w.clamp(0.0, 1.0);
        color
            .truncate()
            .clamp(Vec3::ZERO, Vec3::splat(alpha))
            .extend(alpha)
            .to_array()
    }
}

struct Scene<'a> {
    context: &'a ProjectionContext,
    meshes: Vec<(&'a ProjectionMesh, bevy::math::Affine3A, Vec3)>,
}

impl Scene<'_> {
    fn occluded(&self, owner: usize, point: Vec3) -> bool {
        let ray = point - self.context.camera;
        let distance = ray.length();
        // Relative tolerance keeps a surface from hiding itself.
        let limit = 1.0 - 1e-4 * distance.max(1.0) / distance.max(f32::MIN_POSITIVE);
        if limit <= 0.0 {
            return false;
        }
        let blocks = |index: usize| {
            let (mesh, inverse, origin) = &self.meshes[index];
            mesh.surface
                .occluded(*origin, inverse.transform_vector3(ray), limit, mesh.sides)
        };
        // A surface most often hides behind itself.
        blocks(owner) || (0..self.meshes.len()).any(|i| i != owner && blocks(i))
    }

    fn sample(&self, face: &Face, owner: usize, texel: u32, uv: Vec2) -> Option<Sample> {
        let point = face.point(uv);
        let position = self.context.source_position(point)?;
        let ray = (point - self.context.camera).normalize_or_zero();
        let (low, high) = GRAZING;
        let t = ((face.normal.dot(ray).abs() - low) / (high - low)).clamp(0.0, 1.0);
        let weight = t * t * (3.0 - 2.0 * t) * face.turning(uv);
        if weight <= 0.0 || self.occluded(owner, point) {
            return None;
        }
        // Canvas distance covered by one atlas texel in each direction.
        let step = |offset| {
            self.context
                .project(face.point(uv + offset))
                .map_or(Vec2::ZERO, |p| (p - position).abs())
        };
        let reach = step(Vec2::new(face.texel.x, 0.0)) + step(Vec2::new(0.0, face.texel.y));
        Some(Sample {
            texel,
            position,
            reach: reach.clamp(Vec2::ONE, Vec2::splat(MAX_REACH)),
            weight,
        })
    }
}

/// One visible receiver triangle in world space.
struct Face {
    id: u32,
    origin: Vec3,
    /// World offset per unit of U and V.
    axes: [Vec3; 2],
    normal: Vec3,
    uvs: [Vec2; 3],
    texel: Vec2,
    /// Paint kept at each corner where the surface turns out of sight.
    kept: [f32; 3],
}
impl Face {
    fn new(mesh: &ProjectionMesh, camera: Vec3, id: u32, resolution: (u32, u32)) -> Option<Self> {
        let uvs = mesh.surface.face_uvs(id)?;
        let local = mesh.surface.face_positions(id);
        let facing = (local[1] - local[0])
            .cross(local[2] - local[0])
            .dot(camera - local[0]);
        let shown = match mesh.sides {
            FaceSides::Both => facing != 0.0,
            FaceSides::Front => facing > 0.0,
            FaceSides::Back => facing < 0.0,
        };
        if !shown || uvs.iter().any(|uv| !uv.is_finite()) {
            return None;
        }
        let [a, b, c] = local.map(|p| mesh.transform.transform_point(p));
        let (e1, e2) = (uvs[1] - uvs[0], uvs[2] - uvs[0]);
        let determinant = e1.perp_dot(e2);
        if determinant.abs() < 1e-14 {
            return None;
        }
        let (p1, p2) = (b - a, c - a);
        let u = (p1 * e2.y - p2 * e1.y) / determinant;
        let v = (p2 * e1.x - p1 * e2.x) / determinant;
        // Visibility ends at whole triangles, which draws a staircase on a coarse
        // curved surface. A corner that touches a hidden triangle lies closer to
        // edge-on than the surface bends there, so paint fades out before it.
        // Flat surfaces do not bend and keep all of it.
        let linear = Mat3::from(mesh.transform.affine().matrix3);
        let eye = mesh.transform.transform_point(camera);
        let world = [a, b, c];
        let side = p1.cross(p2).dot(eye - a).signum();
        let kept = std::array::from_fn(|corner| {
            let (normal, bend) = mesh.surface.corner_bend(id, corner, linear);
            let facing = side * normal.dot((eye - world[corner]).normalize_or_zero());
            let low = bend.min(TURNING.0);
            let high = (bend * 3.0).min(TURNING.1);
            if high <= low + 1e-4 {
                1.0
            } else {
                ((facing - low) / (high - low)).clamp(0.0, 1.0)
            }
        });
        Some(Self {
            id,
            origin: a - u * uvs[0].x - v * uvs[0].y,
            axes: [u, v],
            normal: p1.cross(p2).try_normalize()?,
            uvs,
            texel: Vec2::new(1.0 / resolution.0 as f32, 1.0 / resolution.1 as f32),
            kept,
        })
    }
    fn turning(&self, uv: Vec2) -> f32 {
        let [a, b, c] = self.uvs;
        let area = (b - a).perp_dot(c - a);
        let v = (uv - a).perp_dot(c - a) / area;
        let w = (b - a).perp_dot(uv - a) / area;
        let t =
            (self.kept[0] * (1.0 - v - w) + self.kept[1] * v + self.kept[2] * w).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
    fn point(&self, uv: Vec2) -> Vec3 {
        self.origin + self.axes[0] * uv.x + self.axes[1] * uv.y
    }
    fn contains(&self, uv: Vec2) -> bool {
        let [a, b, c] = self.uvs;
        let area = (b - a).perp_dot(c - a);
        let v = (uv - a).perp_dot(c - a) / area;
        let w = (b - a).perp_dot(uv - a) / area;
        v >= -1e-5 && w >= -1e-5 && v + w <= 1.0 + 1e-5
    }
    /// Texel rows whose centers can lie inside, clipped to the atlas.
    fn rows(&self, height: u32) -> std::ops::Range<u32> {
        span(self.uvs.map(|uv| uv.y), height)
    }
}

fn span(values: [f32; 3], size: u32) -> std::ops::Range<u32> {
    let min = values.into_iter().fold(f32::INFINITY, f32::min).max(0.0);
    let max = values
        .into_iter()
        .fold(f32::NEG_INFINITY, f32::max)
        .min(1.0);
    let start = (min * size as f32).floor() as u32;
    let end = ((max * size as f32).ceil().max(0.0) as u32).min(size);
    start.min(end)..end
}

pub(crate) fn build_mapping(
    context: &ProjectionContext,
    meshes: &[ProjectionMesh],
) -> ProjectionMapping {
    let scene = Scene {
        context,
        meshes: meshes
            .iter()
            .filter(|mesh| {
                let determinant = mesh.transform.affine().matrix3.determinant();
                determinant.is_finite() && determinant.abs() > 1e-20
            })
            .map(|mesh| {
                let inverse = mesh.transform.affine().inverse();
                (mesh, inverse, inverse.transform_point3(context.camera))
            })
            .collect(),
    };
    let tiles = context
        .resolution
        .map(|n| n.div_ceil(SOURCE_TILE))
        .max(UVec2::ONE);
    let mut receivers = HashMap::new();
    for owner in 0..scene.meshes.len() {
        let (mesh, _, camera) = scene.meshes[owner];
        let Some(receiver) = &mesh.receiver else {
            continue;
        };
        let samples = map_receiver(&scene, owner, mesh, receiver, camera);
        receivers.insert(
            mesh.entity,
            group_by_tile(samples, receiver.resolution, tiles),
        );
    }
    // Receivers lost to a degenerate transform still need their old paint removed.
    for mesh in meshes {
        if let Some(receiver) = &mesh.receiver {
            receivers
                .entry(mesh.entity)
                .or_insert_with(|| group_by_tile(Vec::new(), receiver.resolution, tiles));
        }
    }
    ProjectionMapping {
        source: context.resolution,
        tiles,
        receivers,
    }
}

fn map_receiver(
    scene: &Scene,
    owner: usize,
    mesh: &ProjectionMesh,
    receiver: &Receiver,
    camera: Vec3,
) -> Vec<Sample> {
    let (width, height) = receiver.resolution;
    const FACES: usize = 2048;
    let count = mesh.surface.face_count();
    let mut faces = in_parallel(count.div_ceil(FACES), |chunk| {
        let start = chunk * FACES;
        (start..(start + FACES).min(count))
            .filter_map(|id| Face::new(mesh, camera, id as u32, receiver.resolution))
            .collect()
    });
    // The first triangle wins a shared texel, whichever thread was quicker.
    faces.sort_unstable_by_key(|face| face.id);
    let mut bands = vec![Vec::new(); height.div_ceil(BAND) as usize];
    for (index, face) in faces.iter().enumerate() {
        let rows = face.rows(height);
        if !rows.is_empty() {
            for band in rows.start / BAND..=(rows.end - 1) / BAND {
                bands[band as usize].push(index);
            }
        }
    }
    let center = |x: u32, y: u32| {
        Vec2::new(
            (x as f32 + 0.5) / width as f32,
            (y as f32 + 0.5) / height as f32,
        )
    };
    let mut samples = in_parallel(bands.len(), |band| {
        let first = band as u32 * BAND;
        let mut filled = vec![false; (width * BAND) as usize];
        let mut found = Vec::new();
        for &index in &bands[band] {
            let face = &faces[index];
            let rows = face.rows(height);
            for y in rows.start.max(first)..rows.end.min(first + BAND) {
                for x in span(face.uvs.map(|uv| uv.x), width) {
                    let slot = ((y - first) * width + x) as usize;
                    let uv = center(x, y);
                    if filled[slot] || !face.contains(uv) {
                        continue;
                    }
                    if let Some(sample) = scene.sample(face, owner, y * width + x, uv) {
                        filled[slot] = true;
                        found.push(sample);
                    }
                }
            }
        }
        found
    });
    // Filtering reads just past chart borders, so continue the paint there.
    if let Some(atlas) = &receiver.atlas {
        const CHUNK: usize = 512;
        samples.extend(in_parallel(faces.len().div_ceil(CHUNK), |chunk| {
            let mut found = Vec::new();
            for face in faces.iter().skip(chunk * CHUNK).take(CHUNK) {
                for (texel, weights) in atlas.gutter_texels(face.id) {
                    let uv =
                        face.uvs[0] * weights.x + face.uvs[1] * weights.y + face.uvs[2] * weights.z;
                    found.extend(scene.sample(face, owner, texel, uv));
                }
            }
            found
        }));
    }
    samples
}

fn group_by_tile(samples: Vec<Sample>, resolution: (u32, u32), tiles: UVec2) -> ReceiverMapping {
    let tile = |sample: &Sample| {
        let tile = (sample.position.as_uvec2() / SOURCE_TILE).min(tiles - 1);
        (tile.y * tiles.x + tile.x) as usize
    };
    let mut tile_start = vec![0u32; (tiles.x * tiles.y) as usize + 1];
    for sample in &samples {
        tile_start[tile(sample) + 1] += 1;
    }
    for i in 1..tile_start.len() {
        tile_start[i] += tile_start[i - 1];
    }
    let mut next = tile_start.clone();
    let mut ordered = samples.clone();
    for sample in samples {
        let slot = &mut next[tile(&sample)];
        ordered[*slot as usize] = sample;
        *slot += 1;
    }
    ReceiverMapping {
        resolution,
        samples: ordered,
        tile_start,
    }
}

/// Run independent jobs over the available cores; a mapping is rebuilt when the
/// view or scene changes, and the user is waiting for it.
pub(crate) fn in_parallel<T: Send>(jobs: usize, work: impl Fn(usize) -> Vec<T> + Sync) -> Vec<T> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8)
        .min(jobs);
    if cfg!(target_arch = "wasm32") || threads <= 1 {
        return (0..jobs).flat_map(work).collect();
    }
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut found = Vec::new();
                    loop {
                        let job = next.fetch_add(1, Ordering::Relaxed);
                        if job >= jobs {
                            return found;
                        }
                        found.extend(work(job));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("projection worker panicked"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(resolution: u32) -> ProjectionContext {
        ProjectionContext {
            camera: Vec3::new(0.0, 0.0, 2.0),
            invert_culling: false,
            world_to_canvas: Mat4::from_translation(-Vec3::Z),
            size: Vec2::splat(2.0),
            resolution: UVec2::splat(resolution),
        }
    }
    fn mesh(id: u64, mesh: Mesh, transform: Transform, resolution: Option<u32>) -> ProjectionMesh {
        let surface = crate::surface_cache::build(&mesh).unwrap();
        ProjectionMesh {
            entity: Entity::from_bits(id),
            transform: transform.into(),
            sides: FaceSides::Front,
            receiver: resolution.map(|n| Receiver {
                resolution: (n, n),
                atlas: SurfaceAtlas::new(surface.clone(), n, n).map(Arc::new),
            }),
            surface,
        }
    }
    fn project(
        mapping: &ProjectionMapping,
        entity: Entity,
        pixels: &[[f32; 4]],
    ) -> HashMap<u32, [f32; 4]> {
        let mut out = HashMap::new();
        mapping.all(entity, pixels, |texel, color| {
            assert!(out.insert(texel, color).is_none(), "one sample per texel");
        });
        out
    }

    #[test]
    fn canvas_position_orientation_and_nonuniform_transform() {
        let mut context = context(2);
        let at = |c: &ProjectionContext, x, y, z| c.source_position(Vec3::new(x, y, z));
        assert_eq!(at(&context, -1.0, 1.0, 0.0), Some(Vec2::new(0.5, 0.5)));
        assert_eq!(at(&context, 1.0, 1.0, 0.0), Some(Vec2::new(1.5, 0.5)));
        assert_eq!(at(&context, -1.0, -1.0, 0.0), Some(Vec2::new(0.5, 1.5)));
        assert!(at(&context, 0.0, 0.0, 1.5).is_none(), "before the canvas");
        assert!(at(&context, 5.0, 0.0, 0.0).is_none(), "beside the canvas");
        context.world_to_canvas = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 3.0, 1.0),
            Quat::IDENTITY,
            Vec3::Z,
        )
        .inverse();
        assert_eq!(at(&context, 2.0, -3.0, 0.0), Some(Vec2::new(1.5, 1.5)));
    }

    #[test]
    fn atlas_has_no_holes_and_nearer_objects_block_it() {
        let rectangle = || Rectangle::new(4.0, 4.0).mesh().build();
        let target = Entity::from_bits(1);
        let receiver = || mesh(1, rectangle(), Transform::IDENTITY, Some(8));
        let mapping = build_mapping(&context(2), &[receiver()]);
        assert_eq!(mapping.receivers[&target].len(), 64);
        let blocker = mesh(2, rectangle(), Transform::from_xyz(0.0, 0.0, 0.5), None);
        let mapping = build_mapping(&context(2), &[receiver(), blocker]);
        assert_eq!(mapping.receivers[&target].len(), 0);
    }

    #[test]
    fn material_facing_selects_receivers_and_occluders_alike() {
        use crate::surface_cache::visible_sides;
        use bevy::render::render_resource::Face;
        let rectangle = || Rectangle::new(4.0, 4.0).mesh().build();
        for mirrored in [false, true] {
            let x = if mirrored { -1.0 } else { 1.0 };
            for cull in [Some(Face::Back), Some(Face::Front), None] {
                let shown = cull.is_none() || (cull == Some(Face::Back)) != mirrored;
                let scale = Vec3::new(x, 1.0, 1.0);
                let mut receiver = mesh(1, rectangle(), Transform::from_scale(scale), Some(8));
                receiver.sides = visible_sides(cull, &receiver.transform);
                let mapping = build_mapping(&context(2), &[receiver]);
                let count = |m: &ProjectionMapping| m.receivers[&Entity::from_bits(1)].len();
                assert_eq!(count(&mapping), if shown { 64 } else { 0 });

                let place = Transform::from_xyz(0.0, 0.0, 0.5).with_scale(scale);
                let mut blocker = mesh(2, rectangle(), place, None);
                blocker.sides = visible_sides(cull, &blocker.transform);
                let receiver = mesh(1, rectangle(), Transform::IDENTITY, Some(8));
                let mapping = build_mapping(&context(2), &[receiver, blocker]);
                assert_eq!(count(&mapping), if shown { 0 } else { 64 });
            }
        }
    }

    /// The canvas image must reappear when the painted object is viewed again.
    #[test]
    fn projected_gradient_is_smooth_and_lands_where_it_was_painted() {
        let size = 64;
        let context = context(size);
        let pixels: Vec<[f32; 4]> = (0..size * size)
            .map(|i| {
                let (x, y) = (i % size, i / size);
                [x as f32 / 64.0, y as f32 / 64.0, 0.0, 1.0]
            })
            .collect();
        let sphere = mesh(
            1,
            Sphere::new(1.0).mesh().uv(64, 32),
            Transform::from_xyz(0.0, 0.0, -1.0),
            Some(256),
        );
        let surface = sphere.surface.clone();
        let transform = sphere.transform;
        let mapping = build_mapping(&context, &[sphere]);
        let painted = project(&mapping, Entity::from_bits(1), &pixels);
        assert!(painted.len() > 5000);
        let mut checked = 0;
        for face in 0..surface.face_count() as u32 {
            let uvs = surface.face_uvs(face).unwrap();
            let uv = (uvs[0] + uvs[1] + uvs[2]) / 3.0;
            let texel = (uv.y * 256.0) as u32 * 256 + (uv.x * 256.0) as u32;
            let p = surface.face_positions(face);
            let world = transform.transform_point((p[0] + p[1] + p[2]) / 3.0);
            let normal = (world - transform.translation()).normalize();
            if normal.dot((context.camera - world).normalize()) < 0.3 {
                continue;
            }
            let at = context.source_position(world).unwrap();
            let color = painted[&texel];
            assert!((color[0] * 64.0 + 0.5 - at.x).abs() < 1.0);
            assert!((color[1] * 64.0 + 0.5 - at.y).abs() < 1.0);
            assert_eq!(color[3], 1.0);
            checked += 1;
        }
        assert!(checked > 200, "{checked}");
    }

    #[test]
    fn paint_fades_out_before_a_coarse_surface_turns_away() {
        let context = context(256);
        let pixels = vec![[1.0; 4]; 256 * 256];
        let entity = Entity::from_bits(1);
        let sphere = mesh(
            1,
            Sphere::new(0.6).mesh().uv(24, 12),
            Transform::from_xyz(0.0, 0.0, -1.0),
            Some(256),
        );
        let surface = sphere.surface.clone();
        let mapping = build_mapping(&context, &[sphere]);
        let painted = project(&mapping, entity, &pixels);
        let camera = context.camera - Vec3::new(0.0, 0.0, -1.0);
        let texel = |uv: Vec2| (uv.y * 256.0) as u32 * 256 + (uv.x * 256.0) as u32;
        let shown = |face: u32| {
            let [a, b, c] = surface.face_positions(face);
            (b - a).cross(c - a).dot(camera - a) > 0.0
        };
        let (mut rim, mut middle) = (0, 0);
        for face in (0..surface.face_count() as u32).filter(|&f| shown(f)) {
            let uvs = surface.face_uvs(face).unwrap();
            for (edge, neighbor) in surface.neighbors(face).into_iter().enumerate() {
                if neighbor != painting::surface_mesh::NO_FACE && !shown(neighbor) {
                    let inside = uvs[0].lerp(uvs[1], 0.5).lerp(uvs[2], 0.34);
                    let middle_of_edge = uvs[edge].lerp(uvs[(edge + 1) % 3], 0.5);
                    let at = middle_of_edge.lerp(inside, 0.1);
                    let alpha = painted.get(&texel(at)).map_or(0.0, |color| color[3]);
                    assert!(alpha < 0.1, "paint ends abruptly with {alpha}");
                    rim += 1;
                }
            }
            let p = surface.face_positions(face);
            let center = (p[0] + p[1] + p[2]) / 3.0;
            if center.normalize().dot((camera - center).normalize()) > 0.75 {
                let color = painted[&texel((uvs[0] + uvs[1] + uvs[2]) / 3.0)];
                assert!(color[3] > 0.9999, "{color:?}");
                middle += 1;
            }
        }
        assert!(rim > 10 && middle > 20, "{rim} {middle}");

        // A flat surface keeps its paint right up to a grazing view.
        let floor = mesh(
            1,
            Plane3d::new(Vec3::Y, Vec2::splat(0.5))
                .mesh()
                .subdivisions(4)
                .build(),
            Transform::from_xyz(0.0, -0.35, 0.0),
            Some(64),
        );
        let painted = project(&build_mapping(&context, &[floor]), entity, &pixels);
        assert!(painted.len() > 3000, "{}", painted.len());
        assert!(painted.values().all(|color| color[3] > 0.9999));
    }

    #[test]
    fn local_canvas_edits_update_exactly_the_texels_a_full_pass_would() {
        let size = SOURCE_TILE * 3;
        let context = context(size);
        let mapping = build_mapping(
            &context,
            &[mesh(
                1,
                Sphere::new(1.0).mesh().uv(32, 16),
                Transform::from_xyz(0.0, 0.0, -1.0),
                Some(128),
            )],
        );
        let entity = Entity::from_bits(1);
        let mut pixels = vec![[0.0; 4]; (size * size) as usize];
        let before = project(&mapping, entity, &pixels);
        // Fill the middle tile to its borders.
        for y in SOURCE_TILE..SOURCE_TILE * 2 {
            for x in SOURCE_TILE..SOURCE_TILE * 2 {
                pixels[(y * size + x) as usize] = [0.5, 0.25, 0.0, 0.5];
            }
        }
        let after = project(&mapping, entity, &pixels);
        let mut partial = before.clone();
        let mut touched = 0;
        mapping.changed(entity, &pixels, &[UVec2::ONE], |texel, color| {
            partial.insert(texel, color);
            touched += 1;
        });
        assert_eq!(partial, after);
        assert!(
            touched > 0 && touched < before.len(),
            "{touched} of {}",
            before.len()
        );
    }

    /// Run with `--release --ignored --nocapture`.
    #[test]
    #[ignore = "timing report"]
    fn benchmark_mapping() {
        let context = context(1024);
        let started = std::time::Instant::now();
        let sphere = mesh(
            1,
            Sphere::new(1.0).mesh().uv(256, 128),
            Transform::from_xyz(0.0, 0.0, -1.0),
            Some(1024),
        );
        println!("surface and atlas: {:?}", started.elapsed());
        let started = std::time::Instant::now();
        let mapping = build_mapping(&context, &[sphere]);
        println!("mapping: {:?}", started.elapsed());
        let entity = Entity::from_bits(1);
        let pixels = vec![[0.5; 4]; 1024 * 1024];
        let started = std::time::Instant::now();
        let mut count = 0;
        mapping.all(entity, &pixels, |_, _| count += 1);
        println!(
            "full projection: {:?} for {count} texels",
            started.elapsed()
        );
        let started = std::time::Instant::now();
        count = 0;
        mapping.changed(entity, &pixels, &[UVec2::splat(4)], |_, _| count += 1);
        println!(
            "one canvas tile: {:?} for {count} texels",
            started.elapsed()
        );
    }
}
