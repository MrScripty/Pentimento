//! Geometry, materials and textures as the shader reads them, in the layouts of scene.wgsl.
use super::images::{Kind, Pages, REC709, REPEATS, SRGB, half4};
use super::*;
use crate::{AlphaMode, Material, Texture};
use painting::RayIndex;
use std::collections::{BinaryHeap, HashMap, HashSet};

pub(super) const NONE: u32 = u32::MAX;
/// Depth of the walk in the shader.
const STACK: u32 = 64;
/// Nodes or triangles that an entry of the stack can tell apart.
const MOST_PLACES: usize = 1 << 28;
/// Parts of each object that the upper levels tell apart, and of the whole scene.
const PARTS: usize = 16;
const MOST_PARTS: usize = 1 << 16;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Node {
    low_a: [f32; 3],
    child_a: u32,
    high_a: [f32; 3],
    child_b: u32,
    low_b: [f32; 3],
    count_a: u32,
    high_b: [f32; 3],
    count_b: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Triangle {
    a: [f32; 3],
    object: u32,
    b: [f32; 3],
    face: u32,
    c: [f32; 3],
    kind: u32,
}

const SOLID: u32 = 1;
const MOVING: u32 = 2;
/// A piece of a strand, with its radii in place of the last corner.
const STRAND: u32 = 4;
/// In place of the number of triangles: an object that shares its shape.
const ENTER: u32 = 15;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Object {
    corners: u32,
    normals: u32,
    uvs: u32,
    colors: u32,
    look: u32,
    root: u32,
    root_count: u32,
    graph: u32,
    motion: u32,
    place: u32,
    inner: u32,
    inner_count: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Look {
    base: [f32; 4],
    emission: [f32; 4],
    f0: [f32; 4],
    surface: [f32; 4],
    finish: [f32; 4],
    coat: [f32; 4],
    reach: [f32; 4],
    far_color: [f32; 4],
    uv: [f32; 4],
    shift: [f32; 4],
    fine: [f32; 4],
    hair: [f32; 4],
    maps_a: [u32; 4],
    maps_b: [u32; 4],
    maps_c: [u32; 4],
}

/// Chance to take the entry itself as bits of a number, the other choice, the packed
/// triangle and its object.
pub(super) type Emitter = [u32; 4];

/// A box with what is in it: a node, or triangles if there is a count.
#[derive(Clone, Copy)]
struct Child {
    low: Vec3,
    high: Vec3,
    first: u32,
    count: u32,
    depth: u32,
}

pub(super) struct Tree {
    pub nodes: Vec<Node>,
    pub triangles: Vec<Triangle>,
    pub objects: Vec<Object>,
    /// First and last packed triangle of each object.
    spans: Vec<Range<usize>>,
}

impl Tree {
    pub fn pack(studio: &Studio) -> Result<Self, String> {
        let objects = &studio.objects;
        // A shared shape ends shadows only if nothing shines through any of its copies.
        let mut clear = HashSet::new();
        let mut counted = HashSet::new();
        let copies = objects
            .iter()
            .filter_map(|o| Some((o, o.surface.place()?.shape)));
        for (object, shape) in copies.clone() {
            if !ends_light(studio, object) {
                clear.insert(shape);
            }
        }
        let extra = objects.iter().filter(|o| match o.surface.place() {
            Some(place) => counted.insert(place.shape),
            None => true,
        });
        let faces: usize = extra.map(|o| o.surface.face_count()).sum();
        let mut shapes = HashMap::new();
        let mut tree = Self {
            nodes: reserve(faces + objects.len() * PARTS + 1)?,
            triangles: reserve(faces + 1)?,
            objects: vec![Object::zeroed(); objects.len()],
            spans: vec![0..0; objects.len()],
        };
        // The walk begins at the first node, which is always there.
        tree.nodes.push(Node::zeroed());
        // Fog has no surface.
        let parts = (0..objects.len() as u32)
            .filter(|&i| !objects[i as usize].volume_only())
            .map(|i| tree.object(i, studio, &clear, &mut shapes));
        let parts = parts.collect();
        let root = tree.scene(parts)?;
        let nothing = tree.nothing();
        let depth = match root {
            Some(child) if child.count == 0 => {
                tree.nodes[0] = tree.nodes[child.first as usize];
                child.depth
            }
            other => {
                tree.nodes[0] = node(other.unwrap_or(nothing), nothing);
                1
            }
        };
        if depth >= STACK {
            return Err("The scene is nested too deeply for the GPU".into());
        }
        // The stack keeps a count beside each index.
        if tree.nodes.len().max(tree.triangles.len()) > MOST_PLACES {
            return Err("The scene has too many triangles for the GPU".into());
        }
        Ok(tree)
    }

    /// A leaf that no ray hits.
    fn nothing(&mut self) -> Child {
        self.triangles.push(Triangle::zeroed());
        Child {
            low: Vec3::ZERO,
            high: Vec3::ZERO,
            first: self.triangles.len() as u32 - 1,
            count: 1,
            depth: 0,
        }
    }

    fn join(&mut self, at: usize, a: Child, b: Child) -> Child {
        self.nodes[at] = node(a, b);
        Child {
            low: a.low.min(b.low),
            high: a.high.max(b.high),
            first: at as u32,
            count: 0,
            depth: 1 + a.depth.max(b.depth),
        }
    }

    fn place(&mut self) -> usize {
        self.nodes.push(Node::zeroed());
        self.nodes.len() - 1
    }

    /// Join the objects. Their large parts are sorted by place whatever object they belong
    /// to, because objects that stand in each other share much of their boxes.
    fn scene(&mut self, mut parts: Vec<Child>) -> Result<Option<Child>, String> {
        if parts.len() > 1 {
            let size = |c: &Child| {
                let size = c.high - c.low;
                size.x * size.y + size.y * size.z + size.z * size.x
            };
            // Areas are positive, so their bits are in the same order.
            let mut largest: BinaryHeap<_> = parts
                .iter()
                .enumerate()
                .map(|(i, part)| (size(part).to_bits(), i))
                .collect();
            let most = (parts.len() * PARTS).min(MOST_PARTS);
            while parts.len() < most
                && let Some((_, i)) = largest.pop()
            {
                let part = parts[i];
                if part.count > 0 {
                    continue;
                }
                let [a, b] = self.nodes[part.first as usize].children(part.depth - 1);
                largest.push((size(&a).to_bits(), i));
                largest.push((size(&b).to_bits(), parts.len()));
                parts[i] = a;
                parts.push(b);
            }
        }
        let boxes: Vec<_> = parts.iter().map(|c| (c.low, c.high)).collect();
        let index = RayIndex::new(&boxes).map_err(|e| e.to_string())?;
        if boxes.is_empty() {
            return Ok(None);
        }
        Ok(Some(self.upper(&mut index.preorder(), &parts)))
    }

    fn upper<'a>(
        &mut self,
        walk: &mut impl Iterator<Item = (Vec3, Vec3, &'a [u32])>,
        parts: &[Child],
    ) -> Child {
        let (_, _, children) = walk.next().expect("branches have two children");
        if children.is_empty() {
            let at = self.place();
            let a = self.upper(walk, parts);
            let b = self.upper(walk, parts);
            return self.join(at, a, b);
        }
        let mut all: Vec<_> = children.iter().map(|&i| parts[i as usize]).collect();
        while let (Some(b), Some(a)) = (all.pop(), all.pop()) {
            let at = self.place();
            let both = self.join(at, a, b);
            all.insert(0, both);
            if all.len() == 1 {
                return both;
            }
        }
        // A leaf with a single part ends the loop after its first `pop`.
        parts[children[0] as usize]
    }

    fn object(
        &mut self,
        index: u32,
        studio: &Studio,
        clear: &HashSet<u32>,
        shapes: &mut HashMap<u32, (Child, Range<usize>)>,
    ) -> Child {
        let object = &studio.objects[index as usize];
        if let Some(place) = object.surface.place() {
            let (root, span) = shapes.entry(place.shape).or_insert_with(|| {
                let first = self.triangles.len();
                let mesh = object.surface.own();
                let solid = !clear.contains(&place.shape);
                let kind = if solid { SOLID } else { 0 } | strand(object);
                let root = self.mesh(&mut mesh.index().preorder(), mesh, index, kind);
                (root, first..self.triangles.len())
            });
            self.spans[index as usize] = span.clone();
            let packed = &mut self.objects[index as usize];
            (packed.root, packed.root_count) = (index, ENTER);
            (packed.inner, packed.inner_count) = (root.first, root.count);
            packed.look = object.material as u32;
            let (low, high) = object.surface.bounds();
            return Child {
                low,
                high,
                first: index,
                count: ENTER,
                // The way back takes a place of its own.
                depth: root.depth + 2,
            };
        }
        let solid = ends_light(studio, object);
        let moves = !object.surface.later().is_empty();
        let kind = if solid { SOLID } else { 0 } | if moves { MOVING } else { 0 } | strand(object);
        let first = self.triangles.len();
        let mesh = object.surface.own();
        let root = self.mesh(&mut mesh.index().preorder(), mesh, index, kind);
        self.spans[index as usize] = first..self.triangles.len();
        let packed = &mut self.objects[index as usize];
        (packed.root, packed.root_count) = (root.first, root.count);
        packed.look = object.material as u32;
        root
    }

    fn mesh<'a>(
        &mut self,
        walk: &mut impl Iterator<Item = (Vec3, Vec3, &'a [u32])>,
        surface: &crate::shape::Shape,
        object: u32,
        kind: u32,
    ) -> Child {
        let (low, high, faces) = walk.next().expect("branches have two children");
        if faces.is_empty() {
            let at = self.place();
            let a = self.mesh(walk, surface, object, kind);
            let b = self.mesh(walk, surface, object, kind);
            return self.join(at, a, b);
        }
        let first = self.triangles.len() as u32;
        self.triangles.extend(faces.iter().map(|&face| {
            let [a, b, c] = surface.packed(face).map(|p| p.to_array());
            Triangle {
                a,
                b,
                c,
                object,
                face,
                kind,
            }
        }));
        Child {
            low,
            high,
            first,
            count: faces.len() as u32,
            depth: 0,
        }
    }

    #[cfg(test)]
    pub fn faces(&self) -> impl Iterator<Item = u32> {
        let triangles = self
            .spans
            .iter()
            .flat_map(|span| &self.triangles[span.clone()]);
        triangles.map(|t| t.face)
    }

    /// Everything that may glow, so that a triangle is found with one number according to
    /// its area (Vose 1991), and the area of all.
    pub fn emitters(&self, studio: &Studio) -> Result<(Vec<Emitter>, f32), String> {
        let mut found = Vec::new();
        let mut total = 0f64;
        for (object, span) in studio.objects.iter().zip(&self.spans) {
            if !crate::emitter::can_emit(studio, object) {
                continue;
            }
            found.try_reserve(span.len()).map_err(|e| e.to_string())?;
            for i in span.clone() {
                let corners = object.surface.face_positions(self.triangles[i].face);
                let [a, b, c] = corners.map(|p| p.as_dvec3());
                let area = 0.5 * (b - a).cross(c - a).length();
                if area > 0. {
                    total += area;
                    found.push((area, i as u32, object.index));
                }
            }
        }
        let share = found.len() as f64 / total;
        let mut left: Vec<f64> = found.iter().map(|(area, ..)| area * share).collect();
        let mut out: Vec<Emitter> = found
            .iter()
            .enumerate()
            .map(|(i, (_, triangle, object))| [1f32.to_bits(), i as u32, *triangle, *object])
            .collect();
        let (mut small, mut large): (Vec<usize>, Vec<usize>) =
            (0..left.len()).partition(|&i| left[i] < 1.);
        while let (Some(&few), Some(&many)) = (small.last(), large.last()) {
            small.pop();
            out[few][0] = (left[few] as f32).to_bits();
            out[few][1] = many as u32;
            left[many] -= 1. - left[few];
            if left[many] < 1. {
                large.pop();
                small.push(many);
            }
        }
        Ok((out, total as f32))
    }
}

impl Node {
    /// What it holds, at most this deep.
    fn children(&self, depth: u32) -> [Child; 2] {
        let child = |low: [f32; 3], high: [f32; 3], first, count| Child {
            low: low.into(),
            high: high.into(),
            first,
            count,
            depth: if count > 0 { 0 } else { depth },
        };
        [
            child(self.low_a, self.high_a, self.child_a, self.count_a),
            child(self.low_b, self.high_b, self.child_b, self.count_b),
        ]
    }
}

fn node(a: Child, b: Child) -> Node {
    Node {
        low_a: a.low.to_array(),
        high_a: a.high.to_array(),
        child_a: a.first,
        count_a: a.count,
        low_b: b.low.to_array(),
        high_b: b.high.to_array(),
        child_b: b.first,
        count_b: b.count,
    }
}

fn strand(object: &crate::Geometry) -> u32 {
    object.surface.strands().map_or(0, |_| STRAND)
}

fn ends_light(studio: &Studio, object: &crate::Geometry) -> bool {
    if object.surface.strands().is_some() {
        return true;
    }
    match &object.materialx {
        Some(graph) => graph.solid(),
        None => {
            let material = &studio.materials[object.material];
            is_solid(material, &object.colors, &studio.textures)
        }
    }
}

/// Whether nothing shines through, so that a shadow ray can end there.
fn is_solid(material: &Material, colors: &[[f32; 4]], textures: &[Texture]) -> bool {
    let whole = |i: Option<usize>| {
        i.is_none_or(|i| {
            let t = &textures[i];
            t.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255)
                && t.acescg.iter().all(|p| p[3] == 1.)
        })
    };
    let covers = matches!(material.alpha_mode, AlphaMode::Opaque)
        || (material.base_color[3] == 1.
            && colors.iter().all(|c| c[3] == 1.)
            && whole(material.base_texture));
    let glass = match material.finish_texture {
        Some(i) => textures[i].rgba.as_chunks::<4>().0.iter().any(|p| p[0] > 0),
        None => material.transmission > 0.,
    };
    covers && !glass
}

/// Turn a direction into two numbers of 16 bits. After Cigolle et al. 2014, "A Survey of
/// Efficient Representations for Independent Unit Vectors".
fn pack_normal(n: Vec3) -> u32 {
    let size = n.abs().element_sum();
    if size == 0. {
        return 0x8000_8000;
    }
    let mut p = n.truncate() / size;
    if n.z < 0. {
        let side = Vec2::select(p.cmpge(Vec2::ZERO), Vec2::ONE, Vec2::NEG_ONE);
        p = (1. - Vec2::new(p.y, p.x).abs()) * side;
    }
    let [x, y] = p
        .to_array()
        .map(|v| u32::from((v.clamp(-1., 1.) * 32767.).round() as i16 as u16));
    x | y << 16
}

/// What a graph needs of its object: its number, the time, the place in the world and the
/// way back.
const GRAPH_WORDS: usize = 26;

/// The place of a shared shape in the world, and the way back.
const PLACE_WORDS: usize = 24;

fn graph_words(out: &mut Vec<u32>, object: &crate::Geometry, graph: Option<u32>) -> u32 {
    let Some(number) = graph else {
        return NONE;
    };
    let at = out.len() as u32;
    let world = object.world_from_local;
    let frames = [world, world.inverse()].map(|m| m.to_cols_array());
    out.extend([number, object.seconds.to_bits()]);
    out.extend(frames.as_flattened().iter().map(|v| v.to_bits()));
    at
}

/// Corners, normals, coordinates and colors of all vertices in one array, and the number of
/// the graph of each object that has one. The data of the fog is last.
pub(super) fn attributes(
    studio: &Studio,
    objects: &mut [Object],
    graphs: &[Option<u32>],
    fog: &[u32],
) -> Result<Vec<u32>, String> {
    let mut counted = HashSet::new();
    let words = studio.objects.iter().map(|o| {
        let graph = o.materialx.as_ref().map_or(0, |_| GRAPH_WORDS);
        if let Some(place) = o.surface.place()
            && !counted.insert(place.shape)
        {
            return graph + PLACE_WORDS;
        }
        let place = o.surface.place().map_or(0, |_| PLACE_WORDS);
        let vertices = o.normals.len();
        let uvs = usize::from(o.surface.face_uvs(0).is_some());
        let steps = o.surface.later().len();
        let motion = if steps == 0 {
            0
        } else {
            2 + 12 * (steps + 1) + 4 * steps * vertices
        };
        let shape = 3 * o.surface.face_count() + vertices * (1 + 2 * uvs) + 4 * o.colors.len();
        shape + graph + motion + place
    });
    let words = words.sum::<usize>() + fog.len();
    if words >= NONE as usize {
        return Err("The scene has too many vertices for the GPU".into());
    }
    let mut out = reserve(words)?;
    let mut shapes = HashMap::<u32, [u32; 4]>::new();
    for ((from, to), graph) in studio.objects.iter().zip(objects).zip(graphs) {
        let surface = from.surface.own();
        to.place = NONE;
        if let Some(place) = from.surface.place() {
            to.place = out.len() as u32;
            let frames = [place.world_from_shape, place.shape_from_world];
            let frames = frames.map(|m| m.to_cols_array());
            out.extend(frames.as_flattened().iter().map(|v| v.to_bits()));
        }
        let known = from.surface.place().and_then(|p| shapes.get(&p.shape));
        if let Some(&[corners, normals, uvs, colors]) = known {
            (to.corners, to.normals, to.uvs, to.colors) = (corners, normals, uvs, colors);
            (to.graph, to.motion) = (graph_words(&mut out, from, *graph), NONE);
            continue;
        }
        to.corners = out.len() as u32;
        for face in 0..surface.face_count() as u32 {
            out.extend(surface.render_corners(face));
        }
        to.normals = out.len() as u32;
        out.extend(from.normals.iter().map(|n| pack_normal(*n)));
        to.uvs = NONE;
        if !surface.uvs().is_empty() {
            to.uvs = out.len() as u32;
            out.extend(surface.uvs().iter().flatten().map(|v| v.to_bits()));
        }
        to.colors = NONE;
        if !from.colors.is_empty() {
            to.colors = out.len() as u32;
            out.extend(from.colors.iter().flatten().map(|v| v.to_bits()));
        }
        if let Some(place) = from.surface.place() {
            shapes.insert(place.shape, [to.corners, to.normals, to.uvs, to.colors]);
        }
        to.graph = graph_words(&mut out, from, *graph);
        to.motion = NONE;
        if !surface.later().is_empty() {
            to.motion = out.len() as u32;
            out.extend([surface.later().len() as u32, from.normals.len() as u32]);
            let frames = std::iter::once(&from.world_from_local).chain(&from.later_frames);
            out.extend(frames.flat_map(|m| m.to_cols_array()).map(f32::to_bits));
            let places = surface.later().iter().flatten();
            out.extend(places.flat_map(|p| p.to_array()).map(f32::to_bits));
            out.extend(from.later_normals.iter().flatten().map(|n| pack_normal(*n)));
        }
    }
    out.extend_from_slice(fog);
    Ok(out)
}

pub(super) fn looks(studio: &Studio) -> Vec<Look> {
    let to_working = studio.working_space.from_rec709();
    let color = |v: [f32; 3]| to_working * Vec3::from(v);
    let map = |i: Option<usize>| i.map_or(NONE, |i| i as u32);
    let look = |m: &Material| {
        let [r, g, b, alpha] = m.base_color;
        let mut flags = u32::from(m.unlit) | u32::from(m.flip_normal_map_y) << 1;
        let mut threshold = 0.;
        match m.alpha_mode {
            AlphaMode::Opaque => {}
            AlphaMode::Mask(t) => (threshold, flags) = (t, flags | 4),
            AlphaMode::Blend => flags |= 8,
        }
        let body = &m.body;
        let uv = m.uv_transform;
        Look {
            base: color([r, g, b]).extend(alpha).to_array(),
            emission: color(m.emission)
                .extend(m.emissive_exposure_weight)
                .to_array(),
            f0: color(m.dielectric_f0).extend(body.reflections).to_array(),
            surface: [m.metallic, m.roughness, m.ior.max(1.), threshold],
            finish: [m.transmission, m.finish_coat, m.glow, m.sheen],
            coat: [m.coat, m.coat_roughness, body.scatter, body.glow],
            reach: Vec3::from(body.reach).extend(body.through).to_array(),
            far_color: Vec3::from(body.far_color)
                .extend(body.reach_texture.map_or(0., |(_, scale)| scale))
                .to_array(),
            uv: uv.matrix2.to_cols_array(),
            shift: [uv.translation.x, uv.translation.y, m.dispersion, 0.],
            fine: [
                m.anisotropy,
                m.anisotropy_rotation,
                m.film_thickness,
                m.film_ior,
            ],
            hair: [m.hair.around, m.hair.tilt, 0., 0.],
            maps_a: [
                map(m.base_texture),
                map(m.normal_texture),
                map(m.surface_texture),
                map(m.occlusion_texture),
            ],
            maps_b: [
                map(m.emission_texture),
                map(m.reflectance_texture),
                map(m.finish_texture),
                map(body.amounts_texture),
            ],
            maps_c: [
                map(body.reach_texture.map(|(i, _)| i)),
                map(body.far_color_texture),
                flags,
                0,
            ],
        }
    };
    studio.materials.iter().map(look).collect()
}

pub(super) fn textures(studio: &Studio, pages: &mut Pages) -> Result<(), String> {
    let extended = crate::ColorSpace::AcesCg.transform_to(studio.working_space);
    for texture in &studio.textures {
        let flags = (u32::from(texture.srgb) * SRGB) | (u32::from(texture.repeats) * REPEATS);
        let size = [texture.width, texture.height];
        if texture.acescg.is_empty() {
            pages.add(size, Kind::Bytes, flags, &texture.rgba)?;
            continue;
        }
        let pixels = texture
            .acescg
            .par_iter()
            .map(|&[r, g, b, a]| (extended * Vec3::new(r, g, b)).extend(a));
        half4(pages, size, flags, pixels.collect())?;
    }
    Ok(())
}

/// Pack the pictures of graphs behind the others.
pub(super) fn graph_pictures(
    studio: &Studio,
    pictures: &[crate::materialx::card::Bound],
    pages: &mut Pages,
) -> Result<(), String> {
    use crate::materialx::card::{Texels, texels};
    for picture in pictures {
        let size = [picture.0.width(), picture.0.height()];
        match texels(picture, studio.working_space) {
            Texels::Bytes { rgba, srgb, rec709 } => {
                let flags = (u32::from(srgb) * SRGB) | (u32::from(rec709) * REC709);
                pages.add(size, Kind::Bytes, flags, &rgba)?;
            }
            Texels::Numbers(pixels) => half4(pages, size, 0, pixels)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same steps as in the shader.
    fn unpack_normal(bits: u32) -> Vec3 {
        let e = [bits as u16 as i16, (bits >> 16) as u16 as i16];
        let e = Vec2::from(e.map(|v| (f32::from(v) / 32767.).max(-1.)));
        let mut n = e.extend(1. - e.x.abs() - e.y.abs());
        let fold = (-n.z).max(0.);
        n.x += if n.x >= 0. { -fold } else { fold };
        n.y += if n.y >= 0. { -fold } else { fold };
        n.normalize()
    }

    #[test]
    fn packed_normals_come_back_closely_all_around() {
        let mut worst = 0f32;
        for i in 0..20_000 {
            let y = 1. - 2. * (i as f32 + 0.5) / 20_000.;
            let angle = i as f32 * 2.399_963;
            let r = (1. - y * y).sqrt();
            let n = Vec3::new(r * angle.cos(), y, r * angle.sin());
            worst = worst.max(unpack_normal(pack_normal(n)).distance(n));
        }
        assert!(worst < 1e-4, "{worst}");
        for axis in [
            Vec3::X,
            Vec3::NEG_X,
            Vec3::Y,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
        ] {
            assert!(unpack_normal(pack_normal(axis)).distance(axis) < 1e-6);
        }
        assert_eq!(pack_normal(Vec3::ZERO), 0x8000_8000);
    }
}
