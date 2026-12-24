//! Time what live materials need on large objects:
//! `cargo run -p painting --release --example procedural_profile [sectors] [texels]`.
use glam::Vec3;
use painting::procedural::{
    MaskKind, MaskLayer, MaskStack, Painted, Placement, Preview, Program, SurfaceInputs,
    built_in_materials,
};
use painting::{SurfaceAtlas, SurfaceMesh};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// A lumpy ball, so that every measurement has something to find.
fn ball(sectors: u32) -> SurfaceMesh {
    let stacks = sectors / 2;
    let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..=stacks {
        let polar = PI * i as f32 / stacks as f32;
        for j in 0..=sectors {
            let angle = TAU * (j % sectors) as f32 / sectors as f32;
            let d = Vec3::new(
                polar.sin() * angle.cos(),
                polar.cos(),
                -polar.sin() * angle.sin(),
            );
            let lumps = (d * 9.0).to_array().map(f32::sin);
            let radius = 0.5 + 0.06 * lumps[0] * lumps[1] * lumps[2];
            positions.push((d * radius).to_array());
            uvs.push([j as f32 / sectors as f32, i as f32 / stacks as f32]);
        }
    }
    for i in 0..stacks {
        for j in 0..sectors {
            let a = i * (sectors + 1) + j;
            let b = a + sectors + 1;
            if i > 0 {
                indices.extend([a, b, a + 1]);
            }
            if i + 1 < stacks {
                indices.extend([a + 1, b, b + 1]);
            }
        }
    }
    SurfaceMesh::new(&positions, &uvs, indices.into_iter()).expect("a ball is a surface")
}

fn main() {
    let mut arguments = std::env::args().skip(1).map(|a| a.parse::<u32>());
    let sectors = arguments.next().and_then(Result::ok).unwrap_or(316);
    let size = arguments.next().and_then(Result::ok).unwrap_or(2048);
    let mesh = Arc::new(ball(sectors.max(8)));
    println!("{} triangles, {size} texels a side", mesh.face_count());
    let time = |what: &str, work: &mut dyn FnMut()| {
        let start = Instant::now();
        work();
        println!("{what}: {:.0?}", start.elapsed());
    };
    let mut atlas = None;
    time("layout", &mut || {
        atlas = SurfaceAtlas::new(mesh.clone(), size, size);
    });
    let atlas = atlas.expect("the ball has a layout");
    let mut inputs = None;
    time("texels", &mut || {
        inputs = Some(SurfaceInputs::of_atlas(&atlas, Placement::default()));
    });
    let inputs = inputs.expect("made above");
    let stop = AtomicBool::new(false);
    let run = |program: &Program| {
        program
            .run(&inputs, Painted::default(), &stop)
            .expect("nothing stops it")
    };
    for kind in [
        MaskKind::Edges,
        MaskKind::Cavities,
        MaskKind::Occlusion,
        MaskKind::Thickness,
        MaskKind::Light,
        MaskKind::Facing,
        MaskKind::Noise,
    ] {
        let mask = MaskLayer {
            id: 0,
            kind,
            on: true,
            values: Default::default(),
            graph: None,
        };
        let stack = MaskStack { masks: vec![mask] };
        let program = Program::masks(&stack).expect("a plain mask");
        time(&format!("{kind:?} mask, first"), &mut || {
            run(&program);
        });
        time(&format!("{kind:?} mask, again"), &mut || {
            run(&program);
        });
    }
    let preview = Preview::new(96, 0.5);
    for material in built_in_materials() {
        let graph = material.graph();
        let program = Program::material(&graph).expect("tested");
        run(&program);
        let nodes = graph.nodes.len();
        time(&format!("{} ({nodes} nodes)", material.label), &mut || {
            run(&program);
        });
        preview.material(&program);
        time("  its picture at 96 pixels", &mut || {
            preview.material(&program);
        });
    }
}
