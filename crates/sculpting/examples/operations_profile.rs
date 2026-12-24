//! Time of the operations on a whole surface, without a display.
//!
//! `cargo run -p sculpting --features bevy --release --example operations_profile --
//! <faces>`. A sphere is subdivided once to about that many faces; every other
//! operation then starts from the result. Computing runs in the background of the
//! editor. Installing and undoing block it. Times are in milliseconds.
#[cfg(not(feature = "bevy"))]
fn main() {
    eprintln!("Run with --features bevy");
}

#[cfg(feature = "bevy")]
fn main() {
    bench::main();
}

#[cfg(feature = "bevy")]
mod bench {
    use bevy::prelude::*;
    use sculpting::{
        BrushPreset, ChunkedMesh, Filter, MaskOperation, Operation, SculptingPipeline,
    };
    use std::time::Instant;

    fn timed<T>(work: impl FnOnce() -> T) -> (T, f64) {
        let start = Instant::now();
        let result = work();
        (result, start.elapsed().as_secs_f64() * 1000.0)
    }

    /// Resident memory now and at its highest, in MB.
    fn memory() -> [usize; 2] {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        ["VmRSS", "VmHWM"].map(|name| {
            let line = status.lines().find(|line| line.starts_with(name));
            let size = line.and_then(|line| line.split_whitespace().nth(1)?.parse::<usize>().ok());
            size.unwrap_or(0) / 1024
        })
    }

    /// Perform one operation, and undo it unless it is kept.
    fn run(
        pipeline: &mut SculptingPipeline,
        mesh: &mut ChunkedMesh,
        operation: Operation,
        keep: bool,
    ) {
        let name = format!("{operation:?}");
        let name = name.split(" {").next().unwrap_or_default();
        let name = match operation {
            Operation::Filter { filter, .. } => format!("{filter:?} filter"),
            _ => name.to_owned(),
        };
        let (result, compute) = timed(|| operation.apply(mesh));
        let result = match result {
            Ok(result) => result,
            Err(error) => return println!("{name:<26} failed: {error}"),
        };
        let faces = result.total_face_count();
        let (installed, install) = timed(|| pipeline.install(mesh, result));
        installed.unwrap();
        let undo = match keep {
            true => 0.0,
            false => {
                let (undone, time) = timed(|| pipeline.restore_history(mesh, false));
                assert!(undone.unwrap(), "{name} cannot be undone");
                time
            }
        };
        let [now, peak] = memory();
        println!("{name:<26}{faces:>11}{compute:>9.0}{install:>9.0}{undo:>9.0}{now:>9}{peak:>9}");
    }

    pub fn main() {
        let faces = std::env::args().nth(1).and_then(|s| s.parse().ok());
        let faces: f32 = faces.unwrap_or(270_000.0);
        let rings = ((faces / 16.0).sqrt() as u32).max(4);
        let source = Sphere::new(1.0).mesh().uv(rings * 2, rings);
        let mut mesh = ChunkedMesh::from_bevy_mesh(&source).unwrap();
        drop(source);
        let mut pipeline = SculptingPipeline::new(BrushPreset::push());
        pipeline.reset_history(0, &mut mesh, None).unwrap();
        println!("{} faces at the start", mesh.total_face_count());
        println!(
            "{:<26}{:>11}{:>9}{:>9}{:>9}{:>9}{:>9}",
            "", "faces", "compute", "install", "undo", "MB", "peak MB"
        );
        run(&mut pipeline, &mut mesh, Operation::Subdivide, true);
        let half = mesh.total_face_count() / 2;
        // Half of the surface is masked for the operations on the mask.
        let mut surface = mesh.surface();
        surface.mask = surface
            .positions
            .iter()
            .map(|p| f32::from(p.x > 0.0))
            .collect();
        mesh = surface.into_chunks(mesh.config.clone()).unwrap();
        pipeline.reset_history(0, &mut mesh, None).unwrap();
        for operation in [
            Operation::Mask(MaskOperation::Invert),
            Operation::Mask(MaskOperation::Blur),
            Operation::Mask(MaskOperation::Grow),
            Operation::Filter {
                filter: Filter::Smooth,
                amount: 0.5,
            },
            Operation::Filter {
                filter: Filter::Sharpen,
                amount: 0.5,
            },
            Operation::Filter {
                filter: Filter::Inflate,
                amount: 0.5,
            },
            Operation::Filter {
                filter: Filter::Relax,
                amount: 0.5,
            },
            Operation::Filter {
                filter: Filter::Noise,
                amount: 0.5,
            },
            Operation::Symmetrize {
                axis: 0,
                positive: true,
            },
            Operation::Decimate { ratio: 0.5 },
            Operation::Remesh { faces: half },
            Operation::Remesh { faces: half * 2 },
        ] {
            run(&mut pipeline, &mut mesh, operation, false);
        }
    }
}
