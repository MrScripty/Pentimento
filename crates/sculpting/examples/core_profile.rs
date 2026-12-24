//! Time of everything the editor asks of the sculpting core, without a display.
//!
//! `cargo run -p sculpting --features bevy --release --example core_profile --
//! <faces> <trials>`. The surface is a sphere of about that many faces. All times
//! are in milliseconds.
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
        BrushInput, BrushPreset, ChunkedMesh, DeformationType, PipelineConfig, ScreenSpaceConfig,
        SculptingPipeline,
    };
    use std::time::Instant;

    fn timed<T>(work: impl FnOnce() -> T) -> (T, f64) {
        let start = Instant::now();
        let result = work();
        (result, start.elapsed().as_secs_f64() * 1000.0)
    }

    fn memory() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let line = status.lines().find(|line| line.starts_with("VmRSS"));
        let size = line.and_then(|line| line.split_whitespace().nth(1)?.parse::<usize>().ok());
        size.unwrap_or(0) / 1024
    }

    fn once(name: &str, time: f64) {
        println!("{name:<28}{time:>10.1}   {} MB in use", memory());
    }

    fn report(name: &str, mut times: Vec<f64>) {
        times.sort_by(f64::total_cmp);
        let at = |share: usize| times[(times.len() * share / 100).min(times.len() - 1)];
        println!(
            "{name:<28}{:>10.2}{:>10.2}{:>10.2}",
            at(50),
            at(95),
            at(100)
        );
    }

    /// A point on the sphere along the stroke. It follows the equator, because the
    /// triangles crowd at the poles.
    fn sample(mesh: &ChunkedMesh, angle: f32) -> BrushInput {
        let outward = Vec3::new(angle.sin(), angle.cos(), 0.05).normalize();
        let hit = mesh.raycast(outward * 4.0, -outward).unwrap();
        BrushInput {
            position: hit.position,
            normal: hit.normal,
            pressure: 1.0,
            timestamp_ms: 0,
        }
    }

    pub fn main() {
        let argument = |index| std::env::args().nth(index).and_then(|s| s.parse().ok());
        let faces: usize = argument(1).unwrap_or(270_000);
        let trials = argument(2).unwrap_or(3).max(1);
        let rings = ((faces as f32 / 4.0).sqrt() as u32).max(4);
        let source = Sphere::new(1.0).mesh().uv(rings * 2, rings);
        once("source mesh", 0.0);
        let (mut mesh, time) = timed(|| ChunkedMesh::from_bevy_mesh(&source).unwrap());
        drop(source);
        once("enter: chunks", time);
        let mut pipeline = SculptingPipeline::new(BrushPreset::push());
        let (admitted, time) = timed(|| pipeline.reset_history(0, &mut mesh, None));
        admitted.unwrap();
        once("enter: history", time);
        let (shown, time) = timed(|| mesh.take_changed_meshes());
        once("enter: render meshes", time);
        drop(shown);
        println!(
            "{} faces, {} vertices, {} chunks of up to {} faces, {} MB",
            mesh.total_face_count(),
            mesh.total_vertex_count(),
            mesh.chunk_count(),
            mesh.config.max_faces,
            mesh.retained_bytes() >> 20,
        );

        println!("{:<28}{:>10}{:>10}{:>10}", "", "median", "p95", "max");
        // Radii that cover about 10,000 and 250,000 of 5 million faces.
        for (size, radius, dabs, detail) in [
            ("small", 0.112, 16, false),
            ("large", 0.56, 8, false),
            ("refining", 0.112, 16, true),
        ] {
            for tool in [
                DeformationType::Push,
                DeformationType::Smooth,
                DeformationType::Inflate,
                DeformationType::ClayStrips,
                DeformationType::Mask,
                DeformationType::Grab,
                DeformationType::ElasticGrab,
            ] {
                if detail && !matches!(tool, DeformationType::Push | DeformationType::Grab)
                    // Reaches three radii, which is most of the sphere here.
                    || size == "large" && tool == DeformationType::ElasticGrab
                {
                    continue;
                }
                stroke(
                    &mut mesh,
                    &mut pipeline,
                    trials,
                    size,
                    tool,
                    radius,
                    dabs,
                    detail,
                );
            }
        }

        let (joined, time) = timed(|| mesh.to_bevy_mesh());
        once("leave: one mesh", time);
        drop(joined);
        let (data, time) = timed(|| mesh.data());
        once("save: flat arrays", time);
        let (read, time) = timed(|| ChunkedMesh::from_data(data).unwrap());
        once("open: chunks", time);
        assert!(read.same_authoritative_state(&mesh));
    }

    #[allow(clippy::too_many_arguments)]
    fn stroke(
        mesh: &mut ChunkedMesh,
        pipeline: &mut SculptingPipeline,
        trials: usize,
        size: &str,
        tool: DeformationType,
        radius: f32,
        dabs: usize,
        detail: bool,
    ) {
        let original = mesh.clone();
        pipeline.set_brush_preset(BrushPreset {
            radius,
            strength: 0.2,
            ..BrushPreset::of(tool)
        });
        pipeline.config = PipelineConfig {
            tessellation_enabled: detail,
            ..Default::default()
        };
        // Refining halves the edges of the sphere.
        let edge = (4.0 * std::f32::consts::PI / mesh.total_face_count() as f32).sqrt();
        let pixels = 6.0 / (edge * 0.7);
        pipeline.update_screen_config(ScreenSpaceConfig::new(
            Mat4::from_scale(Vec3::new(1.0, 1.0, 0.0)),
            pixels * 2.0,
            pixels * 2.0,
        ));
        let (mut press, mut dab, mut show) = (Vec::new(), Vec::new(), Vec::new());
        let (mut finish, mut undo, mut pick) = (Vec::new(), Vec::new(), Vec::new());
        let mut moved = 0;
        for trial in 0..trials {
            let turn = trial as f32;
            for step in 0..=dabs {
                let angle = turn + step as f32 * radius * 0.26;
                let (input, time) = timed(|| sample(mesh, angle));
                pick.push(time);
                if step == 0 {
                    pipeline.begin_stroke(0, input);
                }
                let (result, time) = timed(|| pipeline.process_input(input, mesh));
                assert!(result.rejected.is_none(), "{:?}", result.rejected);
                moved = moved.max(result.vertices_modified);
                if step == 0 { &mut press } else { &mut dab }.push(time);
                let (shown, time) = timed(|| mesh.take_changed_meshes());
                show.push(time);
                drop(shown);
            }
            let (end, time) = timed(|| pipeline.end_stroke(mesh));
            assert!(end.rejected.is_none(), "{:?}", end.rejected);
            finish.push(time);
            mesh.take_changed_meshes();
            let (restored, time) = timed(|| {
                let restored = pipeline.restore_history(mesh, false).unwrap();
                mesh.take_changed_meshes();
                restored
            });
            assert!(restored && mesh.same_authoritative_state(&original));
            undo.push(time);
        }
        println!("{tool:?}, {size}, {moved} vertices");
        for (name, times) in [
            ("  pick", pick),
            ("  press", press),
            ("  dab", dab),
            ("  render meshes", show),
            ("  finish", finish),
            ("  undo and render meshes", undo),
        ] {
            report(name, times);
        }
    }
}
