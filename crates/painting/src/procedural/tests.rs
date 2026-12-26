//! Programs over real surfaces: exactness, seams, caching and speed.

use glam::{Mat3, Vec2, Vec3};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use super::catalog::{self, MaskKind, NODES, NodeKind, SocketType};
use super::document::{GraphLink, GraphNode, MaskLayer, MaskStack, MaterialGraph, ParamValue};
use super::{Filled, Painted, Placement, Preview, Program, SurfaceInputs, built_in_materials};
use crate::surface_brush::SurfaceAtlas;
use crate::surface_fill::{SurfaceMask, SurfaceMaskKind, mask_coverage};
use crate::surface_mesh::{SurfaceMesh, SurfacePoint, fixtures};

fn atlas(mesh: SurfaceMesh, size: u32) -> SurfaceAtlas {
    SurfaceAtlas::new(Arc::new(mesh), size, size).unwrap()
}
fn placed(linear: Mat3) -> Placement {
    Placement {
        linear,
        ..Placement::default()
    }
}
fn run(program: &Program, inputs: &SurfaceInputs) -> Filled {
    program
        .run(inputs, Painted::default(), &AtomicBool::new(false))
        .unwrap()
}
fn painted<'a>(mask: &'a [f32], below: &'a [[f32; 4]]) -> Painted<'a> {
    Painted {
        mask: Some(mask),
        below: Some(below),
    }
}
fn number(v: f32) -> ParamValue {
    ParamValue::Number(v)
}
fn chosen(v: &str) -> ParamValue {
    ParamValue::Choice(v.into())
}
fn mask(kind: MaskKind, values: &[(&str, ParamValue)]) -> MaskLayer {
    MaskLayer {
        id: 0,
        kind,
        on: true,
        values: values
            .iter()
            .map(|(k, v)| ((*k).into(), v.clone()))
            .collect(),
        graph: None,
    }
}
fn stack(masks: Vec<MaskLayer>) -> MaskStack {
    let masks = masks
        .into_iter()
        .enumerate()
        .map(|(id, m)| MaskLayer { id: id as u32, ..m });
    MaskStack {
        masks: masks.collect(),
    }
}
fn covered(masks: Vec<MaskLayer>, inputs: &SurfaceInputs) -> Vec<f32> {
    let program = Program::masks(&stack(masks)).unwrap();
    run(&program, inputs).mask.unwrap()
}
fn graph(
    kinds: &[(NodeKind, &[(&str, ParamValue)])],
    links: &[(u32, &str, u32, &str)],
) -> MaterialGraph {
    MaterialGraph {
        nodes: kinds
            .iter()
            .enumerate()
            .map(|(id, (kind, values))| GraphNode {
                id: id as u32,
                kind: *kind,
                values: values
                    .iter()
                    .map(|(k, v)| ((*k).into(), v.clone()))
                    .collect(),
                at: [0.0; 2],
            })
            .collect(),
        links: links
            .iter()
            .map(|(from, output, to, input)| GraphLink {
                from: *from,
                output: (*output).into(),
                to: *to,
                input: (*input).into(),
            })
            .collect(),
    }
}
/// Value of the texel under a point of the surface.
fn at(atlas: &SurfaceAtlas, values: &[f32], place: Vec3) -> f32 {
    let point = atlas
        .mesh()
        .closest_point(place, Mat3::IDENTITY, f32::INFINITY);
    at_point(atlas, values, &point.unwrap())
}
fn at_point(atlas: &SurfaceAtlas, values: &[f32], point: &SurfacePoint) -> f32 {
    let uv = atlas.mesh().uv(point).unwrap();
    let (w, h) = atlas.dimensions();
    let p = (uv * Vec2::new(w as f32, h as f32)).as_uvec2();
    values[(p.y.min(h - 1) * w + p.x.min(w - 1)) as usize]
}

/// A block with a smaller one standing on it, joined into one surface, with
/// corners that hide each other.
fn step_mesh() -> SurfaceMesh {
    let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for (n, (center, half)) in [
        (Vec3::new(0.0, -0.25, 0.0), Vec3::new(0.5, 0.25, 0.5)),
        (Vec3::new(0.0, 0.25, 0.0), Vec3::new(0.2, 0.25, 0.2)),
    ]
    .into_iter()
    .enumerate()
    {
        let cube = fixtures::cube();
        for face in 0..cube.face_count() as u32 {
            let uv = cube.face_uvs(face).unwrap();
            for (p, uv) in cube.face_positions(face).into_iter().zip(uv) {
                indices.push(positions.len() as u32);
                positions.push((center + p * 2.0 * half).to_array());
                uvs.push([uv.x, (uv.y + n as f32) * 0.5]);
            }
        }
    }
    SurfaceMesh::new(&positions, &uvs, indices.into_iter()).unwrap()
}

#[test]
fn the_first_five_masks_give_the_same_result_as_before() {
    let turned = Mat3::from_rotation_z(0.5) * Mat3::from_diagonal(Vec3::new(1.5, 0.8, 1.0));
    let kinds = [
        (SurfaceMaskKind::Edges, MaskKind::Edges),
        (SurfaceMaskKind::Cavities, MaskKind::Cavities),
        (SurfaceMaskKind::Top, MaskKind::Facing),
        (SurfaceMaskKind::Height, MaskKind::Height),
        (SurfaceMaskKind::Noise, MaskKind::Noise),
    ];
    for (mesh, linear) in [
        (fixtures::cube(), Mat3::IDENTITY),
        (fixtures::sphere(0.5, 32, 18), Mat3::IDENTITY),
        (step_mesh(), turned),
        (fixtures::sphere(0.5, 32, 18), turned),
    ] {
        let atlas = atlas(mesh, 128);
        let inputs = SurfaceInputs::of_atlas(&atlas, placed(linear));
        for (before, now) in kinds {
            for (size, amount, contrast, breakup, invert) in [
                (0.1f32, 0.6, 0.5, 0.0, false),
                (0.3, 0.4, 0.9, 0.0, true),
                (0.6, 1.0, 0.0, 0.0, false),
                (
                    0.2,
                    0.5,
                    0.5,
                    if linear == Mat3::IDENTITY { 0.6 } else { 0.0 },
                    false,
                ),
            ] {
                let expected = mask_coverage(
                    &atlas,
                    linear,
                    &SurfaceMask {
                        kind: before,
                        size,
                        amount,
                        contrast,
                        breakup,
                        invert,
                    },
                );
                let mut values = vec![
                    ("amount", number(amount)),
                    ("contrast", number(contrast)),
                    ("breakup", number(breakup)),
                    ("breakup_size", number(size * 100.0)),
                    ("invert", ParamValue::Toggle(invert)),
                ];
                if matches!(now, MaskKind::Edges | MaskKind::Cavities | MaskKind::Noise) {
                    values.push(("size", number(size * 100.0)));
                }
                if now == MaskKind::Noise {
                    values.push(("space", chosen("World")));
                }
                let found = covered(vec![mask(now, &values)], &inputs);
                let worst = expected
                    .iter()
                    .zip(&found)
                    .map(|(a, b)| {
                        // Off the object, the old tool leaves nothing even inverted.
                        (a - b).abs()
                    })
                    .fold(0.0f32, f32::max);
                assert!(worst < 2.0e-3, "{now:?} at {size} differs by {worst}");
            }
        }
    }
}

#[test]
fn patterns_cross_seams_and_do_not_depend_on_the_layout() {
    // The same ball with two different layouts, and with seams inside both.
    let plain = fixtures::sphere(0.5, 64, 32);
    let layout = crate::unwrap::unwrap(&plain, 512, 512).unwrap();
    let positions = (0..plain.vertex_count() as u32).map(|v| plain.position(v));
    let triangles = (0..plain.face_count() as u32).map(|f| plain.triangle(f));
    let again =
        SurfaceMesh::from_joined(positions.collect(), triangles.collect(), layout.uvs).unwrap();
    let (a, b) = (atlas(plain, 512), atlas(again, 512));
    let [on_a, on_b] = [&a, &b].map(|atlas| SurfaceInputs::of_atlas(atlas, Placement::default()));
    for (kind, output, values) in [
        (
            NodeKind::Noise,
            "value",
            &[("size", number(30.0)), ("detail", number(2.0))][..],
        ),
        (NodeKind::Cells, "border", &[("size", number(30.0))]),
        (
            NodeKind::Streaks,
            "value",
            &[
                ("size", number(12.0)),
                ("length", number(60.0)),
                ("detail", number(1.0)),
            ],
        ),
        (
            NodeKind::Wood,
            "rings",
            &[("size", number(12.0)), ("sharpness", number(0.0))],
        ),
        (
            NodeKind::Veins,
            "clouds",
            &[("size", number(60.0)), ("detail", number(1.0))],
        ),
        (NodeKind::Stripes, "value", &[("size", number(25.0))]),
        (NodeKind::Occlusion, "open", &[]),
        (NodeKind::Thickness, "thick", &[]),
        (NodeKind::Curvature, "curvature", &[("size", number(50.0))]),
        (NodeKind::Light, "value", &[]),
    ] {
        let g = graph(&[(NodeKind::Material, &[]), (kind, values)], &[]);
        let program = Program::node(&g, 1, output).unwrap();
        let read = |filled: Filled| -> Vec<f32> {
            filled.color.unwrap().into_iter().map(|c| c[0]).collect()
        };
        let (first, second) = (read(run(&program, &on_a)), read(run(&program, &on_b)));
        let mut worst = 0.0f32;
        let mut spread = (1.0f32, 0.0f32);
        for i in 0..2000 {
            let turn = i as f32 * 2.399_963;
            let y = 0.9 - 1.8 * (i as f32 + 0.5) / 2000.0;
            let around = (1.0 - y * y).sqrt();
            let place = Vec3::new(around * turn.cos(), y, around * turn.sin()) * 0.5;
            let (x, y) = (at(&a, &first, place), at(&b, &second, place));
            worst = worst.max((x - y).abs());
            spread = (spread.0.min(x), spread.1.max(x));
        }
        assert!(worst < 0.12, "{kind:?} differs by {worst} between layouts");
        // A ball is round, open and thick everywhere.
        let shape = [
            NodeKind::Occlusion,
            NodeKind::Thickness,
            NodeKind::Curvature,
        ];
        if !shape.contains(&kind) {
            assert!(spread.1 - spread.0 > 0.2, "{kind:?} shows only {spread:?}");
        }
    }
}

#[test]
fn hidden_corners_thin_places_and_shadows_are_found() {
    let atlas = atlas(step_mesh(), 256);
    let inputs = SurfaceInputs::of_atlas(&atlas, Placement::default());
    let shape = |kind, extra: &[(&str, ParamValue)]| {
        let mut values = vec![("contrast", number(0.0))];
        values.extend(extra.iter().cloned());
        covered(vec![mask(kind, &values)], &inputs)
    };
    let hidden = shape(MaskKind::Occlusion, &[("reach", number(40.0))]);
    let (corner, open) = (Vec3::new(0.21, 0.0, 0.0), Vec3::new(0.0, 0.5, 0.0));
    let rim = Vec3::new(0.49, 0.0, 0.1);
    assert!(
        at(&atlas, &hidden, corner) > 0.25,
        "{}",
        at(&atlas, &hidden, corner)
    );
    assert!(at(&atlas, &hidden, open) < 0.02);
    assert!(at(&atlas, &hidden, rim) < at(&atlas, &hidden, corner) * 0.5);

    let thin = shape(MaskKind::Thickness, &[("reach", number(100.0))]);
    let (post, block) = (Vec3::new(0.2, 0.3, 0.0), Vec3::new(0.0, -0.5, 0.0));
    assert!(at(&atlas, &thin, post) > at(&atlas, &thin, block) + 0.1);

    // Light from the side of the post leaves a shadow on the block behind it.
    let light = |extra: &[(&str, ParamValue)]| {
        let mut values = vec![
            ("from", chosen("Direction")),
            ("direction", ParamValue::Triple([1.0, 1.0, 0.0])),
            ("softness", number(2.0)),
        ];
        values.extend(extra.iter().cloned());
        shape(MaskKind::Light, &values)
    };
    let (behind, before) = (Vec3::new(-0.3, 0.0, 0.0), Vec3::new(0.35, 0.0, 0.0));
    let lit = light(&[]);
    assert!(at(&atlas, &lit, before) > 0.6);
    assert_eq!(at(&atlas, &lit, behind), 0.0);
    let bare = light(&[("shadows", ParamValue::Toggle(false))]);
    assert!(at(&atlas, &bare, behind) > 0.6);
    // The underside never sees it, and a lamp close by lights one side only.
    assert_eq!(at(&atlas, &bare, Vec3::new(0.0, -0.5, 0.1)), 0.0);
    let lamp = shape(
        MaskKind::Light,
        &[
            ("from", chosen("Point")),
            ("point", ParamValue::Triple([100.0, 10.0, 0.0])),
        ],
    );
    assert!(at(&atlas, &lamp, Vec3::new(0.2, 0.2, 0.0)) > 0.8);
    assert_eq!(at(&atlas, &lamp, Vec3::new(-0.2, 0.2, 0.0)), 0.0);
}

#[test]
fn masks_join_in_order_with_their_modes_and_opacity() {
    let atlas = atlas(fixtures::cube(), 64);
    let inputs = SurfaceInputs::of_atlas(&atlas, Placement::default());
    let up = |values: &[(&str, ParamValue)]| {
        let mut all = vec![("contrast", number(1.0))];
        all.extend(values.iter().cloned());
        mask(MaskKind::Facing, &all)
    };
    let side = |blend: &str, opacity: f32| {
        up(&[
            ("direction", ParamValue::Triple([1.0, 0.0, 0.0])),
            ("blend", chosen(blend)),
            ("opacity", number(opacity)),
        ])
    };
    let (top, right, left) = (Vec3::Y * 0.5, Vec3::X * 0.5, Vec3::NEG_X * 0.5);
    let read = |masks: Vec<MaskLayer>| {
        let found = covered(masks, &inputs);
        [top, right, left].map(|p| at(&atlas, &found, p + Vec3::splat(0.01)))
    };
    let near = |a: [f32; 3], b: [f32; 3]| {
        assert!(
            a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1.0e-3),
            "{a:?} {b:?}"
        );
    };
    near(read(vec![up(&[])]), [1.0, 0.0, 0.0]);
    near(read(vec![up(&[]), side("Add", 1.0)]), [1.0, 1.0, 0.0]);
    near(read(vec![up(&[]), side("Lighten", 0.5)]), [1.0, 0.5, 0.0]);
    near(read(vec![up(&[]), side("Multiply", 1.0)]), [0.0, 0.0, 0.0]);
    let not_up = up(&[("invert", ParamValue::Toggle(true))]);
    near(read(vec![not_up.clone()]), [0.0, 1.0, 1.0]);
    near(read(vec![not_up, side("Subtract", 1.0)]), [0.0, 0.0, 1.0]);
    let mut off = side("Add", 1.0);
    off.on = false;
    near(read(vec![up(&[]), off]), [1.0, 0.0, 0.0]);
    // Without any mask nothing is held back, and there is no channel to fill.
    assert!(
        run(&Program::masks(&MaskStack::default()).unwrap(), &inputs)
            .mask
            .is_none()
    );
}

#[test]
fn painted_inputs_and_rows_reach_the_result() {
    let atlas = atlas(fixtures::cube(), 64);
    let inputs = SurfaceInputs::of_atlas(&atlas, Placement::default());
    let g = graph(
        &[
            (NodeKind::Material, &[]),
            (NodeKind::PaintedMask, &[]),
            (NodeKind::ColorBelow, &[]),
        ],
        &[(1, "value", 0, "mask"), (2, "color", 0, "color")],
    );
    let program = Program::material(&g).unwrap();
    assert!(program.uses_painted_mask() && program.uses_color_below());
    assert!(!program.uses_place());
    let count = 64 * 64;
    let mut paint = vec![0.25; count];
    let color = vec![[0.1, 0.2, 0.3, 0.5]; count];
    let stop = AtomicBool::new(false);
    let out = program
        .run(&inputs, painted(&paint, &color), &stop)
        .unwrap();
    let texel = inputs.texels().index(100);
    assert_eq!(out.mask.as_ref().unwrap()[texel], 0.25);
    assert_eq!(out.color.as_ref().unwrap()[texel], [0.2, 0.4, 0.6]);
    // After a stroke only the places it touched are worked out again.
    paint[texel] = 0.75;
    let region = (
        (texel as u32 % 64).clamp(2, 57) - 2,
        texel as u32 / 64,
        9,
        3,
    );
    let part = program
        .run_region(&inputs, painted(&paint, &color), region, &stop)
        .unwrap();
    let whole = program
        .run(&inputs, painted(&paint, &color), &stop)
        .unwrap();
    assert_eq!((part.width, part.height), (9, 3));
    for (i, value) in part.mask.as_ref().unwrap().iter().enumerate() {
        let (x, y) = (region.0 + i as u32 % 9, region.1 + i as u32 / 9);
        let place = (y * 64 + x) as usize;
        assert_eq!(*value, whole.mask.as_ref().unwrap()[place]);
        assert_eq!(
            part.color.as_ref().unwrap()[i],
            whole.color.as_ref().unwrap()[place]
        );
    }
    let outside = (60, 0, 9, 3);
    let refused = program.run_region(&inputs, painted(&paint, &color), outside, &stop);
    assert!(refused.is_none());
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(
        program
            .run(&inputs, painted(&paint, &color), &stop)
            .is_none()
    );
    assert!(
        program
            .run(&inputs, painted(&[0.0; 3], &color), &AtomicBool::new(false))
            .is_none()
    );
}

#[test]
fn measurements_are_kept_until_the_shape_changes() {
    let atlas = atlas(step_mesh(), 256);
    let mut inputs = SurfaceInputs::of_atlas(&atlas, Placement::default());
    let hidden = |amount| {
        let values = [("reach", number(30.0)), ("amount", number(amount))];
        Program::masks(&stack(vec![mask(MaskKind::Occlusion, &values)])).unwrap()
    };
    let first = run(&hidden(0.5), &inputs);
    let made = inputs.measurements();
    assert_eq!(made, 1);
    assert_ne!(run(&hidden(0.8), &inputs), first);
    assert_eq!(inputs.measurements(), made);
    // Turning and moving the object keeps them; scaling does not.
    inputs.place(Placement {
        linear: Mat3::from_rotation_y(1.0),
        origin: Vec3::X,
        ..Placement::default()
    });
    assert_eq!(run(&hidden(0.5), &inputs), first);
    assert_eq!(inputs.measurements(), made);
    inputs.place(placed(Mat3::from_diagonal(Vec3::splat(2.0))));
    assert_eq!(inputs.measurements(), 0);
    assert_ne!(run(&hidden(0.5), &inputs), first);
}

#[test]
fn turning_an_object_carries_patterns_along_and_leaves_up_where_it_is() {
    let atlas = atlas(fixtures::cube(), 64);
    let turn = Mat3::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let [still, turned] =
        [Mat3::IDENTITY, turn].map(|linear| SurfaceInputs::of_atlas(&atlas, placed(linear)));
    let noise = || vec![mask(MaskKind::Noise, &[("size", number(20.0))])];
    let (a, b) = (covered(noise(), &still), covered(noise(), &turned));
    assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1.0e-3));
    let up = |space: &str| {
        let values = [("space", chosen(space)), ("contrast", number(1.0))];
        covered(vec![mask(MaskKind::Facing, &values)], &turned)
    };
    // The object's X side is up now.
    let (x, y) = (Vec3::new(0.5, 0.1, 0.1), Vec3::new(0.1, 0.5, 0.1));
    assert!(at(&atlas, &up("World"), x) > 0.99 && at(&atlas, &up("World"), y) < 0.01);
    assert!(at(&atlas, &up("Object"), x) < 0.01 && at(&atlas, &up("Object"), y) > 0.99);
}

#[test]
fn every_output_is_finite_and_repeats_exactly() {
    let atlas = atlas(step_mesh(), 64);
    let inputs = SurfaceInputs::of_atlas(&atlas, Placement::default());
    // Wild numbers on every input that takes a link.
    let wild = [
        ("Huge", [1.0e30, -1.0e30, 1.0e30]),
        ("Zero", [0.0; 3]),
        ("Small", [-1.0e-20, 1.0e-20, 0.0]),
    ];
    for info in NODES {
        if info.kind == NodeKind::Material {
            continue;
        }
        for output in info.outputs {
            let plain = graph(&[(NodeKind::Material, &[]), (info.kind, &[])], &[]);
            let program = Program::node(&plain, 1, output.key).unwrap();
            let first = run(&program, &inputs);
            assert_eq!(first, run(&program, &inputs), "{:?}", info.kind);
            assert!(first.color.unwrap().iter().flatten().all(|v| v.is_finite()));
            for (name, v) in wild {
                let nodes = [
                    (NodeKind::Material, &[][..]),
                    (info.kind, &[][..]),
                    (NodeKind::VectorMath, &[][..]),
                    (NodeKind::SkinSurface, &[][..]),
                ];
                let mut links = vec![(2, "vector", 3, "color"), (2, "vector", 3, "reach")];
                for input in info.inputs.iter().filter(|i| i.socket.is_some()) {
                    links.push(match input.socket {
                        Some(SocketType::Surface) => (3, "surface", 1, input.key),
                        _ => (2, "vector", 1, input.key),
                    });
                }
                let mut g = graph(&nodes, &links);
                // Multiplied over and over, a constant leaves every useful range.
                let limit = v.map(|c: f32| c.clamp(-1000.0, 1000.0));
                g.nodes[2]
                    .values
                    .insert("a".into(), ParamValue::Triple(limit));
                g.nodes[2]
                    .values
                    .insert("operation".into(), chosen("Multiply"));
                g.nodes[2]
                    .values
                    .insert("b".into(), ParamValue::Triple([1000.0; 3]));
                let filled = run(&Program::node(&g, 1, output.key).unwrap(), &inputs);
                let color = filled.color.unwrap();
                assert!(
                    color.iter().flatten().all(|v| v.is_finite()),
                    "{:?} with {name}",
                    info.kind
                );
                for channel in filled.shading.iter().flat_map(|all| all.iter()) {
                    let sound = |i: usize| (0.0..=1.0).contains(&channel.at(i));
                    let mut texels = 0..color.len();
                    assert!(texels.all(sound), "{:?} with {name}", info.kind);
                }
            }
        }
    }
}

#[test]
fn built_in_materials_are_valid_and_look_different() {
    let preview = Preview::new(48, 0.5);
    let mut pictures: Vec<Vec<u8>> = Vec::new();
    for material in built_in_materials() {
        let graph = material.graph();
        graph
            .check()
            .unwrap_or_else(|e| panic!("{}: {e}", material.key));
        let picture = preview.material(&Program::material(&graph).unwrap());
        for (i, other) in pictures.iter().enumerate() {
            let far: u32 = picture
                .iter()
                .zip(other)
                .map(|(a, b)| u32::from(a.abs_diff(*b)))
                .sum();
            let mean = far as f32 / picture.len() as f32;
            assert!(mean > 3.0, "{} looks like number {i}: {mean}", material.key);
        }
        pictures.push(picture);
        // Everything in a built-in material does something.
        for node in graph.nodes.iter().filter(|n| n.kind != NodeKind::Material) {
            assert!(
                graph.links.iter().any(|l| l.from == node.id),
                "{}: node {} leads nowhere",
                material.key,
                node.id
            );
        }
    }
}

/// The browser tests draw the menus the engine really offers, from this copy.
/// `UPDATE_FIXTURES=1` writes it again.
#[test]
fn the_catalog_used_by_the_browser_tests_is_current() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/ui/fixtures/material-catalog.json"
    );
    #[derive(serde::Serialize)]
    struct Sample {
        catalog: catalog::Catalog,
        materials: Vec<(&'static str, &'static str, &'static str, MaterialGraph)>,
    }
    let sample = Sample {
        catalog: catalog::catalog(),
        materials: built_in_materials()
            .iter()
            .map(|m| (m.key, m.label, m.hint, m.graph()))
            .collect(),
    };
    let now = serde_json::to_string(&sample).unwrap() + "\n";
    if std::env::var_os("UPDATE_FIXTURES").is_some() {
        std::fs::write(path, &now).unwrap();
    }
    let kept = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        kept == now,
        "run this test with UPDATE_FIXTURES=1 and keep {path}"
    );
}
