//! Follows rays through an object on the graphics card.
//!
//! The measurements lie in the card's memory only. They are a little less exact than
//! those of the processor, which makes its own for the result that is kept.

use painting::procedural::SurfaceInputs;
use painting::procedural::measure::{Rays, Spread, Tree};
use painting::procedural::plan::{FLAT_NORMAL, FOOTPRINT, NORMAL, PLACE, Sources};
use std::sync::atomic::AtomicBool;
use wgpu::*;

use super::card::{Card, Pace, Shaders};

/// Points of one piece of work at first. Each follows up to 64 rays.
const PIECE: usize = 1 << 13;

pub(super) const ENTRIES: [&str; 4] = ["occlusion", "thickness", "shadow", "blend"];

pub(super) fn shaders(card: &Card) -> Shaders {
    // Seven lists, of which the last is written.
    card.shaders(include_str!("rays.wgsl"), &ENTRIES, 6)
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Task {
    count: u32,
    first: u32,
    texels: u32,
    probes: u32,
    reach: f32,
    clearance: f32,
    wide: f32,
    cell: f32,
    scale: [f32; 3],
    slots: u32,
    to: [f32; 3],
    near: u32,
}

/// An object as rays see it, kept as long as its surface.
pub(super) struct Body {
    tree: Tree,
    boxes: Buffer,
    corners: Buffer,
    spread: Option<Probes>,
}
struct Probes {
    count: usize,
    texels: Buffer,
    places: Buffer,
    normals: Buffer,
    cells: Buffer,
    cell: f32,
    slots: u32,
}

impl Body {
    pub(super) fn new(card: &Card, inputs: &SurfaceInputs) -> Self {
        let mut tree = inputs.tree();
        let boxes = card.filled(bytemuck::cast_slice(&std::mem::take(&mut tree.boxes)));
        let corners = card.filled(bytemuck::cast_slice(&std::mem::take(&mut tree.corners)));
        let probes = |s: Spread| Probes {
            count: s.texels.len(),
            texels: card.filled(bytemuck::cast_slice(&s.texels)),
            places: card.filled(bytemuck::cast_slice(&s.places)),
            normals: card.filled(bytemuck::cast_slice(&s.normals)),
            cells: card.filled(bytemuck::cast_slice(&s.cells)),
            cell: s.cell,
            slots: s.cells.len() as u32,
        };
        Self {
            tree,
            boxes,
            corners,
            spread: inputs.spread().map(probes),
        }
    }
    pub(super) fn size(&self) -> u64 {
        let spread = self.spread.as_ref().map_or(0, |s| {
            s.texels.size() + s.places.size() + s.normals.size() + s.cells.size()
        });
        self.boxes.size() + self.corners.size() + spread
    }
}

/// One value for every texel. `None` if the card cannot, or if `stop` was raised.
pub(super) fn measure(
    card: &Card,
    body: &Body,
    rays: Rays,
    sources: &Sources,
    stop: &AtomicBool,
) -> Option<Buffer> {
    let count = sources.inputs().texels().len();
    let known = |source| card.known(source, sources, count, stop);
    let (places, normals, flats) = (known(&PLACE)?, known(&NORMAL)?, known(&FLAT_NORMAL)?);
    let tree = &body.tree;
    let mut task = Task {
        texels: count as u32,
        clearance: tree.clearance,
        scale: tree.scale.to_array(),
        ..Task::default()
    };
    let entry = match rays {
        Rays::Occlusion { reach } => {
            task.reach = reach;
            0
        }
        Rays::Thickness { reach } => {
            task.reach = reach;
            1
        }
        Rays::Shadow { to, near, wide } => {
            (task.to, task.near, task.wide) = (to.to_array(), near.into(), wide);
            2
        }
    };
    let shaders = card.ray_shaders()?;
    let result = |count: usize| {
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_SRC;
        card.buffer(count as u64 * 4, usage)
    };
    let spread = body.spread.as_ref().filter(|_| !rays.at_every_texel());
    let extras = match spread {
        Some(probes) => probes.texels.clone(),
        None => known(&FOOTPRINT)?,
    };
    let points = spread.map_or(count, |s| s.count);
    task.probes = spread.is_some().into();
    let found = result(points);
    let lists = [
        &body.boxes,
        &body.corners,
        &places,
        &normals,
        &flats,
        &extras,
        &found,
    ];
    work(card, shaders, entry, task, points, lists, stop)?;
    let Some(probes) = spread else {
        return Some(found);
    };
    task.cell = probes.cell;
    task.slots = probes.slots;
    let blended = result(count);
    let lists = [
        &probes.cells,
        &probes.places,
        &places,
        &normals,
        &probes.normals,
        &found,
        &blended,
    ];
    work(card, shaders, 3, task, count, lists, stop)?;
    Some(blended)
}

/// Run one shader over all points, piece by piece.
fn work(
    card: &Card,
    shaders: &Shaders,
    entry: usize,
    task: Task,
    points: usize,
    lists: [&Buffer; 7],
    stop: &AtomicBool,
) -> Option<()> {
    let uniform = card.buffer(
        size_of::<Task>() as u64,
        BufferUsages::UNIFORM | BufferUsages::COPY_DST,
    );
    let group = card.group(shaders, &uniform, size_of::<Task>() as u64, &lists);
    let mut pace = Pace::new(PIECE, 1 << 19);
    let mut first = 0;
    while first < points {
        let count = pace.piece().min(points - first);
        let task = Task {
            count: count as u32,
            first: first as u32,
            ..task
        };
        card.queue
            .write_buffer(&uniform, 0, bytemuck::bytes_of(&task));
        let mut encoder = card.encoder();
        {
            let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor::default());
            pass.set_pipeline(&shaders.all[entry]);
            pass.set_bind_group(0, &group, &[0]);
            pass.dispatch_workgroups(count.div_ceil(64) as u32, 1, 1);
        }
        pace.send(card, encoder, count, stop)?;
        first += count;
    }
    Some(())
}
