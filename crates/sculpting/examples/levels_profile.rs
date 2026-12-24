//! Time of changing detail levels, without a display.
//!
//! `cargo run -p sculpting --features bevy --example levels_profile -- <faces>
//! <levels>`. The highest level of a sphere gets about that many faces and fine
//! relief. "Compute" runs in the background of the editor; installing and undoing
//! block it. Times are in milliseconds.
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
    use sculpting::{BrushPreset, ChunkedMesh, Filter, LevelChange, Operation, SculptingPipeline};
    use std::time::Instant;

    fn timed<T>(work: impl FnOnce() -> T) -> (T, f64) {
        let start = Instant::now();
        let result = work();
        (result, start.elapsed().as_secs_f64() * 1000.0)
    }

    /// Highest memory use so far, in MB.
    fn peak() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let line = status.lines().find(|line| line.starts_with("VmHWM"));
        let size = line.and_then(|line| line.split_whitespace().nth(1)?.parse::<usize>().ok());
        size.unwrap_or(0) / 1024
    }

    pub fn main() {
        let mut numbers = std::env::args().skip(1).map(|text| text.parse().ok());
        let faces = numbers.next().flatten().unwrap_or(1_000_000usize);
        let levels = numbers.next().flatten().unwrap_or(4usize).max(2);
        let lowest = faces >> (2 * (levels - 1));
        let rings = ((lowest as f32 / 4.0).sqrt() as u32).max(4);
        let source = Sphere::new(1.0).mesh().uv(rings * 2, rings);
        let mut mesh = ChunkedMesh::from_bevy_mesh(&source).unwrap();
        let mut pipeline = SculptingPipeline::new(BrushPreset::push());
        pipeline.reset_history(0, &mut mesh, None).unwrap();
        println!(
            "{:<30}{:>11}{:>9}{:>9}{:>9}{:>9}",
            "", "faces", "compute", "install", "undo MB", "peak MB"
        );
        let mut run = |mesh: &mut ChunkedMesh, name: &str, operation: Operation| {
            let (result, compute) = timed(|| operation.apply(mesh).unwrap());
            let (_, install) = timed(|| pipeline.install(mesh, result).unwrap());
            let faces = mesh.total_face_count();
            let kept = pipeline.history_status().retained_snapshot_bytes >> 20;
            println!(
                "{name:<30}{faces:>11}{compute:>9.0}{install:>9.0}{kept:>9}{:>9}",
                peak()
            );
        };
        let go = |level| Operation::Level(LevelChange::Go(level));
        for _ in 1..levels {
            run(&mut mesh, "add a level", Operation::Level(LevelChange::Add));
        }
        let top = levels - 1;
        run(
            &mut mesh,
            "roughen",
            Operation::Filter {
                filter: Filter::Noise,
                amount: 0.3,
            },
        );
        run(&mut mesh, "down, taking changes in", go(top - 1));
        run(&mut mesh, "up", go(top));
        run(&mut mesh, "down, unchanged", go(top - 1));
        run(&mut mesh, "down to the lowest", go(0));
        run(
            &mut mesh,
            "inflate the lowest",
            Operation::Filter {
                filter: Filter::Inflate,
                amount: 0.5,
            },
        );
        run(&mut mesh, "up to the highest", go(top));
        let (relief, time) = timed(|| sculpting::levels::relief(&mesh, top, 0).unwrap());
        println!(
            "{:<30}{:>11}{time:>9.0}",
            "relief",
            relief.lower.triangles.len()
        );
        let (data, time) = timed(|| mesh.data());
        println!("{:<30}{:>11}{time:>9.0}", "data for saving", "");
        let (read, time) = timed(|| ChunkedMesh::from_data(data).unwrap());
        println!(
            "{:<30}{:>11}{time:>9.0}",
            "data read back",
            read.total_face_count()
        );
        run(
            &mut mesh,
            "delete lower",
            Operation::Level(LevelChange::DeleteLower),
        );
    }
}
