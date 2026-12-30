//! Flatten the existing two levels of acceleration into a single walk.
//! Branches store the address following their subtree. Leaves store a
//! half-open triangle interval, so a ray needs no private traversal stack.
use super::*;
use bytemuck::{Pod, Zeroable};
use painting::RayIndex;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Node {
    low: [f32; 3],
    start_or_skip: u32,
    high: [f32; 3],
    end: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(super) struct Triangle {
    a: [f32; 3],
    object: u32,
    b: [f32; 3],
    face: u32,
    c: [f32; 3],
    padding: u32,
}

pub(super) struct Tree {
    pub nodes: Vec<Node>,
    pub triangles: Vec<Triangle>,
}

impl Tree {
    pub fn pack(index: &RayIndex, objects: &[Geometry], limit: u64) -> Result<Self, String> {
        let (nodes, faces) = objects
            .iter()
            .try_fold(
                (index.preorder().len(), 0usize),
                |(nodes, faces), object| {
                    Some((
                        nodes.checked_add(object.surface.index().preorder().len())?,
                        faces.checked_add(object.surface.face_count())?,
                    ))
                },
            )
            .ok_or("GPU scene size overflow")?;
        // wgpu storage bindings cannot be empty, even for a sky-only shot.
        let counts = [nodes.max(1), faces.max(1)];
        let sizes = [size_of::<Node>(), size_of::<Triangle>()];
        let mut bytes = 0;
        for (count, stride) in counts.into_iter().zip(sizes) {
            if count > u32::MAX as usize || count as u64 > limit / stride as u64 {
                return Err("The scene exceeds the GPU storage buffer limit".into());
            }
            // The u32 index limit above bounds each product and their sum.
            bytes += count as u64 * stride as u64;
        }
        // Allow for the host copy and staging during upload.
        painting::memory::room_for(2 * bytes).map_err(|e| e.to_string())?;
        let mut tree = Self {
            nodes: Vec::new(),
            triangles: Vec::new(),
        };
        tree.nodes
            .try_reserve_exact(counts[0])
            .map_err(|e| e.to_string())?;
        tree.triangles
            .try_reserve_exact(counts[1])
            .map_err(|e| e.to_string())?;
        if nodes == 0 {
            tree.nodes.push(Node {
                start_or_skip: 1,
                ..Node::zeroed()
            });
            tree.triangles.push(Triangle::zeroed());
        } else {
            tree.append(&mut index.preorder(), objects, None);
        }
        Ok(tree)
    }

    fn append<'a>(
        &mut self,
        iter: &mut impl Iterator<Item = (Vec3, Vec3, &'a [u32])>,
        objects: &[Geometry],
        mesh: Option<u32>,
    ) {
        let (low, high, children) = iter.next().expect("RayIndex branches have two children");
        let at = self.nodes.len();
        self.nodes.push(Node {
            low: low.to_array(),
            high: high.to_array(),
            start_or_skip: 0,
            end: 0,
        });
        if children.is_empty() {
            // RayIndex median splits bound recursion at each level.
            self.append(iter, objects, mesh);
            self.append(iter, objects, mesh);
        } else if let Some(object) = mesh {
            self.nodes[at].start_or_skip = self.triangles.len() as u32;
            let surface = &objects[object as usize].surface;
            self.triangles.extend(children.iter().map(|&face| {
                let [a, b, c] = surface.face_positions(face).map(|p| p.to_array());
                Triangle {
                    a,
                    b,
                    c,
                    object,
                    face,
                    padding: 0,
                }
            }));
            self.nodes[at].end = self.triangles.len() as u32;
            return;
        } else {
            for &object in children {
                let index = objects[object as usize].surface.index();
                self.append(&mut index.preorder(), objects, Some(object));
            }
        }
        self.nodes[at].start_or_skip = self.nodes.len() as u32;
    }
}
