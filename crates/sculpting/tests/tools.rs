//! What each tool does to a surface, through the same pipeline the editor uses.
#![cfg(feature = "bevy")]

use bevy::prelude::{Cuboid, Mesh, Meshable, Sphere};
use glam::Vec3;
use sculpting::{
    Alpha, BrushInput, BrushPreset, ChunkedMesh, DeformationType, PipelineConfig,
    SculptingPipeline, StrokeModifiers, SurfaceMesh, TessellationConfig, TessellationMode,
    validate_sculpt_surface,
};

fn sphere(rings: u32) -> ChunkedMesh {
    let mesh = Sphere::new(1.0).mesh().uv(rings * 2, rings);
    ChunkedMesh::from_bevy_mesh(&mesh).unwrap()
}

/// A sphere with even triangles around +Z. The poles, where they crowd, are at ±Y.
fn even_sphere(rings: u32) -> ChunkedMesh {
    let mesh = Sphere::new(1.0).mesh().uv(rings * 2, rings);
    let turn = glam::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    ChunkedMesh::from_bevy_mesh(&mesh.rotated_by(turn)).unwrap()
}

/// A sphere whose triangles are mirrored across the X plane as well.
fn mirrored_sphere(rings: u32) -> ChunkedMesh {
    let source = sphere(rings);
    let mut half = source.surface();
    let on_plane = |p: Vec3| p.x.abs() < 1e-5;
    for p in &mut half.positions {
        if on_plane(*p) {
            p.x = 0.0;
        }
    }
    let count = half.positions.len() as u32;
    half.triangles
        .retain(|corners| corners.iter().all(|v| half.positions[*v as usize].x >= 0.0));
    let image = |v: u32| match half.positions[v as usize].x == 0.0 {
        true => v,
        false => v + count,
    };
    let images = half
        .triangles
        .iter()
        .map(|[a, b, c]| [a, c, b].map(|v| image(*v)));
    let triangles: Vec<_> = half.triangles.iter().copied().chain(images).collect();
    // Keep only used points, in the order of their first use.
    let mut numbers = std::collections::HashMap::new();
    let mut result = SurfaceMesh::default();
    for corners in triangles {
        result.triangles.push(corners.map(|v| {
            *numbers.entry(v).or_insert_with(|| {
                let side = if v < count { 1.0 } else { -1.0 };
                let signs = Vec3::new(side, 1.0, 1.0);
                let at = (v % count) as usize;
                result.positions.push(half.positions[at] * signs);
                result.normals.push(half.normals[at] * signs);
                result.positions.len() as u32 - 1
            })
        }));
    }
    result.into_chunks(source.config).unwrap()
}

fn pipeline(preset: BrushPreset, detail: bool) -> SculptingPipeline {
    let config = PipelineConfig {
        tessellation_enabled: detail,
        tessellation_config: TessellationConfig {
            mode: TessellationMode::Constant,
            target_length: 0.03,
            ..Default::default()
        },
        ..Default::default()
    };
    SculptingPipeline::with_config(preset, config)
}

fn input(position: Vec3, normal: Vec3) -> BrushInput {
    BrushInput {
        position,
        normal,
        pressure: 1.0,
        timestamp_ms: 0,
    }
}

/// Points of a stroke over the sphere around +Z. Tools that move freely leave it.
fn path(tool: DeformationType, steps: usize) -> Vec<BrushInput> {
    let points = (0..=steps).map(|step| {
        let angle = 0.5 * step as f32 / steps as f32;
        let on = Vec3::new(angle.sin(), 0.1, angle.cos()).normalize();
        match tool.moves_freely() {
            true => input(Vec3::new(on.x, 0.1, 1.0 + 0.6 * angle), Vec3::Z),
            false => input(on, on),
        }
    });
    points.collect()
}

fn stroke(
    pipeline: &mut SculptingPipeline,
    mesh: &mut ChunkedMesh,
    path: &[BrushInput],
    modifiers: StrokeModifiers,
) -> usize {
    pipeline.begin_stroke_with(1, path[0], modifiers);
    let mut moved = 0;
    for input in path {
        // The cursor of a stamping tool follows the surface as it changes.
        let mut input = *input;
        if !pipeline.stroke_tool().moves_freely() {
            let outward = input.position.normalize();
            input.position = mesh.raycast(outward * 4.0, -outward).unwrap().position;
        }
        let result = pipeline.process_input(input, mesh);
        assert!(result.rejected.is_none(), "{:?}", result.rejected);
        moved += result.vertices_modified;
    }
    let end = pipeline.end_stroke(mesh);
    assert!(end.rejected.is_none(), "{:?}", end.rejected);
    moved
}

fn plain() -> StrokeModifiers {
    StrokeModifiers::default()
}

fn preset(tool: DeformationType, radius: f32) -> BrushPreset {
    BrushPreset {
        radius,
        ..BrushPreset::of(tool)
    }
}

fn set_mask(mesh: &mut ChunkedMesh, mask: impl Fn(Vec3) -> f32) {
    let mut surface = mesh.surface();
    surface.mask = surface.positions.iter().map(|p| mask(*p)).collect();
    *mesh = surface.into_chunks(mesh.config.clone()).unwrap();
}

#[test]
fn every_tool_changes_the_surface_and_undo_restores_it() {
    for tool in DeformationType::ALL {
        for modifiers in [
            plain(),
            StrokeModifiers {
                invert: true,
                smooth: false,
            },
        ] {
            let mut mesh = sphere(24);
            if tool == DeformationType::Mask && modifiers.invert {
                set_mask(&mut mesh, |_| 1.0);
            }
            let original = mesh.clone();
            let mut pipeline = pipeline(preset(tool, 0.3), true);
            let moved = stroke(&mut pipeline, &mut mesh, &path(tool, 12), modifiers);
            // The path is horizontal and Twist turns with it on any screen.
            assert!(moved > 0, "{tool:?} {modifiers:?}");
            validate_sculpt_surface(&mesh).unwrap();
            assert!(!mesh.same_authoritative_state(&original), "{tool:?}");
            assert!(pipeline.restore_history(&mut mesh, false).unwrap());
            assert!(mesh.same_authoritative_state(&original), "{tool:?}");
        }
    }
}

#[test]
fn masked_vertices_never_move() {
    for tool in DeformationType::ALL {
        if tool == DeformationType::Mask {
            continue;
        }
        let mut mesh = sphere(32);
        set_mask(&mut mesh, |p| if p.y > 0.1 { 1.0 } else { 0.0 });
        let before = mesh.surface();
        let mut pipeline = pipeline(preset(tool, 0.4), false);
        assert!(stroke(&mut pipeline, &mut mesh, &path(tool, 8), plain()) > 0);
        let after = mesh.surface();
        assert_eq!(before.mask, after.mask);
        for ((old, new), mask) in before
            .positions
            .iter()
            .zip(&after.positions)
            .zip(&before.mask)
        {
            assert!(*mask == 0.0 || old == new, "{tool:?}");
        }
    }
}

#[test]
fn a_mask_is_painted_smoothed_erased_and_kept_by_refinement() {
    let mut mesh = sphere(24);
    let mut pipeline = pipeline(preset(DeformationType::Mask, 0.4), true);
    let spot = [input(Vec3::Z, Vec3::Z); 6];
    let strokes = |pipeline: &mut SculptingPipeline, mesh: &mut ChunkedMesh, modifiers| {
        for _ in 0..8 {
            stroke(pipeline, mesh, &spot, modifiers);
        }
    };
    let faces = mesh.total_face_count();
    strokes(&mut pipeline, &mut mesh, plain());
    assert_eq!(mesh.total_face_count(), faces, "masking adds no detail");
    let total = |mesh: &ChunkedMesh| mesh.surface().mask.iter().sum::<f32>();
    let highest = |mesh: &ChunkedMesh| mesh.surface().mask.iter().copied().fold(0.0, f32::max);
    assert_eq!(highest(&mesh), 1.0);

    // Refining under another tool interpolates the mask.
    pipeline.set_brush_preset(preset(DeformationType::Push, 0.8));
    stroke(&mut pipeline, &mut mesh, &spot, plain());
    assert!(mesh.total_face_count() > faces);
    let top = mesh.surface();
    let protected = top.positions.iter().zip(&top.mask);
    let protected: Vec<_> = protected.filter(|(_, mask)| **mask == 1.0).collect();
    assert!(protected.len() > 4);

    pipeline.set_brush_preset(preset(DeformationType::Mask, 0.6));
    let painted = highest(&mesh);
    strokes(
        &mut pipeline,
        &mut mesh,
        StrokeModifiers {
            smooth: true,
            invert: false,
        },
    );
    assert!(highest(&mesh) < painted);
    strokes(
        &mut pipeline,
        &mut mesh,
        StrokeModifiers {
            smooth: false,
            invert: true,
        },
    );
    assert!(total(&mesh) < 0.2 * painted * protected.len() as f32);
}

#[test]
fn mirrored_strokes_are_symmetric_and_never_double() {
    for tool in DeformationType::ALL {
        if matches!(tool, DeformationType::Mask) {
            continue;
        }
        let run = |symmetry: [bool; 3], path: &[BrushInput]| {
            let mut mesh = mirrored_sphere(32);
            let mut pipeline = pipeline(preset(tool, 0.35), false);
            pipeline.brush_engine.symmetry = symmetry;
            stroke(&mut pipeline, &mut mesh, path, plain());
            mesh.surface().positions
        };
        // Beside and across the mirror plane.
        let both = run([true, false, false], &path(tool, 10));
        for point in &both {
            let image = *point * Vec3::new(-1.0, 1.0, 1.0);
            let near = both.iter().map(|p| p.distance(image));
            let near = near.fold(f32::MAX, f32::min);
            assert!(near < 1e-4, "{tool:?}: {point} has no mirror image: {near}");
        }
        // A brush on the plane is its own image.
        let on_plane: Vec<_> = path(tool, 10)
            .into_iter()
            .map(|at| input(at.position.with_x(0.0), at.normal.with_x(0.0).normalize()))
            .collect();
        let (alone, mirrored) = (
            run([false; 3], &on_plane),
            run([true, false, false], &on_plane),
        );
        let largest = |points: &[Vec3]| {
            let source = mirrored_sphere(32).surface().positions;
            let moves = points.iter().zip(&source).map(|(a, b)| a.distance(*b));
            moves.fold(0.0, f32::max)
        };
        let (alone, mirrored) = (largest(&alone), largest(&mirrored));
        assert!(
            mirrored <= alone * 1.1 + 1e-4,
            "{tool:?}: {mirrored} {alone}"
        );
    }
}

#[test]
fn all_eight_images_of_three_axes_are_worked() {
    let mut mesh = sphere(32);
    let before = mesh.surface();
    let mut pipeline = pipeline(preset(DeformationType::Push, 0.2), false);
    pipeline.brush_engine.symmetry = [true; 3];
    let at = Vec3::ONE.normalize();
    stroke(&mut pipeline, &mut mesh, &[input(at, at)], plain());
    let after = mesh.surface();
    let mut octants = [0; 8];
    for (old, new) in before.positions.iter().zip(&after.positions) {
        if old != new {
            assert!(new.length() > old.length());
            octants[(old.cmpgt(Vec3::ZERO)).bitmask() as usize] += 1;
        }
    }
    assert!(octants.iter().all(|count| *count > 3), "{octants:?}");
}

#[test]
fn a_layer_keeps_its_height_where_the_stroke_crosses_itself() {
    let mut mesh = sphere(48);
    let mut pipeline = pipeline(preset(DeformationType::Layer, 0.3), true);
    let mut there_and_back = path(DeformationType::Layer, 12);
    there_and_back.extend(path(DeformationType::Layer, 12).into_iter().rev());
    let height = |mesh: &ChunkedMesh| {
        let positions = mesh.surface().positions;
        positions.iter().map(|p| p.length()).fold(0.0, f32::max) - 1.0
    };
    stroke(&mut pipeline, &mut mesh, &there_and_back, plain());
    let first = height(&mesh);
    // Half strength raises an eighth of the radius.
    assert!((first - 0.0375).abs() < 0.006, "{first}");
    // The next stroke starts a new layer.
    stroke(&mut pipeline, &mut mesh, &there_and_back, plain());
    assert!(height(&mesh) > first * 1.7);
}

#[test]
fn free_tools_take_the_surface_to_the_cursor() {
    let end = Vec3::new(0.2, 0.0, 2.0);
    let path: Vec<_> = (0..=20)
        .map(|step| input(Vec3::Z.lerp(end, step as f32 / 20.0), Vec3::Z))
        .collect();
    for tool in [
        DeformationType::Grab,
        DeformationType::ElasticGrab,
        DeformationType::SnakeHook,
    ] {
        let mut mesh = sphere(48);
        let mut pipeline = pipeline(preset(tool, 0.4), true);
        stroke(&mut pipeline, &mut mesh, &path, plain());
        let positions = mesh.surface().positions;
        let near = positions.iter().map(|p| p.distance(end));
        let near = near.fold(f32::MAX, f32::min);
        assert!(near < 0.15, "{tool:?} ends {near} from the cursor");
    }
}

/// Edges at which the surface turns back on itself by more than 120 degrees.
fn folds(mesh: &ChunkedMesh) -> usize {
    let surface = mesh.surface();
    let mut sides = std::collections::HashMap::<_, Vec<Vec3>>::new();
    for corners in &surface.triangles {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
        let normal = (b - a).cross(c - a).normalize_or_zero();
        for i in 0..3 {
            let (from, to) = (corners[i], corners[(i + 1) % 3]);
            let edge = (from.min(to), from.max(to));
            sides.entry(edge).or_default().push(normal);
        }
    }
    let folded = |sides: &&Vec<Vec3>| matches!(sides[..], [a, b] if a.dot(b) < -0.5);
    sides.values().filter(folded).count()
}

/// Faces that look away from the surface around them.
fn flipped(mesh: &ChunkedMesh) -> usize {
    let surface = mesh.surface();
    let mut normals = vec![Vec3::ZERO; surface.positions.len()];
    let face = |corners: &[u32; 3]| {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
        (b - a).cross(c - a).normalize_or_zero()
    };
    for corners in &surface.triangles {
        for v in corners {
            normals[*v as usize] += face(corners);
        }
    }
    let away = |corners: &&[u32; 3]| {
        let around: Vec3 = corners.iter().map(|v| normals[*v as usize]).sum();
        face(corners).dot(around) < 0.0
    };
    surface.triangles.iter().filter(away).count()
}

#[test]
fn swelling_does_not_fold_the_surface() {
    for (tool, strength, radius, detail) in [
        (DeformationType::Inflate, 0.3, 0.2, true),
        (DeformationType::Inflate, 0.3, 0.6, true),
        (DeformationType::Inflate, 1.0, 0.2, true),
        (DeformationType::Inflate, 1.0, 0.6, true),
        (DeformationType::Inflate, 1.0, 1.0, true),
        (DeformationType::Inflate, 1.0, 0.2, false),
        (DeformationType::Inflate, 1.0, 0.6, false),
        (DeformationType::Inflate, 1.0, 1.0, false),
        (DeformationType::Blob, 1.0, 0.2, true),
        (DeformationType::Blob, 1.0, 0.6, true),
    ] {
        let mut mesh = sphere(64);
        let preset = BrushPreset {
            strength,
            ..preset(tool, radius)
        };
        let mut pipeline = pipeline(preset, detail);
        for _ in 0..4 {
            let path = path(tool, 24);
            stroke(&mut pipeline, &mut mesh, &path, plain());
        }
        let positions = mesh.surface().positions;
        let height = positions.iter().map(|p| p.length()).fold(0.0, f32::max);
        assert!(height > 1.0 + 0.5 * strength * radius, "{tool:?} {height}");
        assert_eq!(
            (folds(&mesh), flipped(&mesh)),
            (0, 0),
            "folds and flipped faces of {tool:?}, {strength} {radius} {detail}"
        );
    }
}

#[test]
fn every_tool_is_visible_and_unlike_the_others() {
    // Bumps, so that tools which only level the surface have work as well.
    let mut source = sphere(64).surface();
    for p in &mut source.positions {
        let bump = (p.x * 23.0).sin() * (p.y * 23.0).cos();
        *p *= 1.0 + 0.01 * bump;
    }
    let original = source.into_chunks(sphere(4).config).unwrap();
    let before = original.surface().positions;
    let radius = 0.3;
    let mut fields: Vec<(DeformationType, Vec<Vec3>)> = Vec::new();
    for tool in DeformationType::ALL {
        if tool == DeformationType::Mask {
            continue; // Changes protection, not the shape.
        }
        let mut mesh = original.clone();
        let mut pipeline = pipeline(preset(tool, radius), false);
        stroke(&mut pipeline, &mut mesh, &path(tool, 16), plain());
        let after = mesh.surface().positions;
        let field: Vec<_> = after.iter().zip(&before).map(|(a, b)| *a - *b).collect();
        let largest = field.iter().map(|d| d.length()).fold(0.0, f32::max);
        assert!(largest > 0.02 * radius, "{tool:?} moves only {largest}");
        fields.push((tool, field));
    }
    let dot = |a: &[Vec3], b: &[Vec3]| -> f32 { a.iter().zip(b).map(|(a, b)| a.dot(*b)).sum() };
    let mut same = Vec::new();
    for (i, (tool, a)) in fields.iter().enumerate() {
        for (other, b) in &fields[..i] {
            // Alike means the same shape of displacement at any strength.
            let alike = dot(a, b) / (dot(a, a) * dot(b, b)).sqrt();
            if alike > 0.98 {
                same.push((*tool, *other, alike));
            }
        }
    }
    assert!(same.is_empty(), "{same:?}");
}

#[test]
fn front_faces_only_spares_the_back_of_a_thin_plate() {
    let plate = |front_faces_only| {
        let mesh = Mesh::from(Cuboid::new(2.0, 2.0, 0.05));
        let mut mesh = ChunkedMesh::from_bevy_mesh(&mesh).unwrap();
        let mut pipeline = pipeline(
            BrushPreset {
                front_faces_only,
                ..preset(DeformationType::Push, 0.3)
            },
            true,
        );
        let at = input(Vec3::Z * 0.025, Vec3::Z);
        pipeline.begin_stroke(1, at);
        pipeline.process_input(at, &mut mesh);
        assert!(pipeline.end_stroke(&mut mesh).rejected.is_none());
        let positions = mesh.surface().positions;
        let back = positions.iter().filter(|p| p.z < 0.024);
        let bent = back.filter(|p| (p.z + 0.025).abs() > 1e-4).count();
        let front = positions.iter().filter(|p| p.z > 0.026).count();
        (front, bent)
    };
    let (front, bent) = plate(true);
    assert!(front > 20 && bent == 0, "{front} {bent}");
    assert!(plate(false).1 > 20);
}

#[test]
fn relief_follows_the_stroke_instead_of_blurring() {
    let run = |alpha| {
        let mut mesh = sphere(200);
        let mut pipeline = pipeline(
            BrushPreset {
                alpha,
                hardness: 1.0,
                autosmooth: 0.0,
                ..preset(DeformationType::Push, 0.25)
            },
            false,
        );
        stroke(
            &mut pipeline,
            &mut mesh,
            &path(DeformationType::Push, 20),
            plain(),
        );
        // Variation of the height along the middle of the stroke.
        let positions = mesh.surface().positions;
        let middle = positions.iter().filter(|p| {
            let on = p.normalize();
            p.z > 0.0 && (on.y - 0.1).abs() < 0.12 && on.x > 0.1 && on.x < 0.35
        });
        let heights: Vec<f32> = middle.map(|p| p.length()).collect();
        let mean = heights.iter().sum::<f32>() / heights.len() as f32;
        let spread = heights.iter().map(|h| (h - mean).powi(2)).sum::<f32>();
        (spread / heights.len() as f32).sqrt() / (mean - 1.0)
    };
    let smooth = run(Alpha::None);
    for alpha in [
        Alpha::Noise,
        Alpha::Pores,
        Alpha::Scales,
        Alpha::Cracks,
        Alpha::Fabric,
        Alpha::Bark,
    ] {
        let relief = run(alpha);
        assert!(relief > smooth + 0.1, "{alpha:?}: {relief} {smooth}");
    }
}

#[test]
fn constant_detail_gives_the_requested_edge_length() {
    let mut mesh = sphere(16);
    let mut pipeline = pipeline(preset(DeformationType::Push, 0.4), true);
    pipeline.config.tessellation_config.target_length = 0.04;
    for _ in 0..3 {
        stroke(
            &mut pipeline,
            &mut mesh,
            &path(DeformationType::Push, 10),
            plain(),
        );
    }
    let surface = mesh.surface();
    let mut lengths = Vec::new();
    for corners in &surface.triangles {
        let [a, b, c] = corners.map(|v| surface.positions[v as usize]);
        let middle = Vec3::new(0.25, 0.1, 1.0).normalize();
        if a.normalize().distance(middle) < 0.2 {
            lengths.extend([a.distance(b), b.distance(c), c.distance(a)]);
        }
    }
    let mean = lengths.iter().sum::<f32>() / lengths.len() as f32;
    assert!((0.025..0.055).contains(&mean), "{mean}");
}

/// Largest swing of the slope along a stroke, in degrees, on the top and on the
/// sides of the stroke. Shading shows it as bands across. The path wobbles by the
/// size of a pixel, like that of any mouse.
fn ripple(preset: BrushPreset) -> [f32; 2] {
    let radius = preset.radius;
    let mut mesh = even_sphere(400);
    let mut pipeline = pipeline(preset, false);
    let side = |angle: f32| 0.02 * angle;
    let path: Vec<_> = (0..=240)
        .map(|step| {
            let angle = 1.2 * step as f32 / 240.0;
            let pixel = |x: f32| (x / 0.0023).round() * 0.0023;
            let (x, y) = (pixel(angle.sin()), pixel(side(angle)));
            let on = Vec3::new(x, y, (1.0 - x * x - y * y).sqrt());
            input(on, on)
        })
        .collect();
    stroke(&mut pipeline, &mut mesh, &path, plain());
    let swing = |aside: f32| {
        let step = 0.008;
        let heights: Vec<f32> = (0..=50)
            .map(|i| {
                let angle = 0.4 + step * i as f32;
                let y = aside * radius + side(angle);
                let out = Vec3::new(angle.sin(), y, angle.cos()).normalize();
                mesh.raycast(out * 4.0, -out).unwrap().position.length()
            })
            .collect();
        let slopes = heights.windows(2).map(|h| ((h[1] - h[0]) / step).atan());
        let (low, high) = slopes.fold((f32::MAX, f32::MIN), |(l, h), s| (l.min(s), h.max(s)));
        (high - low).to_degrees()
    };
    let worst = |places: [f32; 3]| places.map(swing).into_iter().fold(0.0, f32::max);
    [worst([0.0, 0.25, 0.5]), worst([0.75, 0.85, 0.95])]
}

#[test]
fn strokes_leave_no_bands_across() {
    use DeformationType::*;
    let tools = [
        Push, DrawSharp, Clay, ClayStrips, Layer, Inflate, Blob, Crease, Flatten, Fill, Scrape,
        Pinch,
    ];
    let bands = tools.map(|tool| (tool, ripple(preset(tool, 0.2))));
    println!("{bands:?}");
    let even = |[top, sides]: [f32; 2]| top < 4.0 && sides < 8.0;
    assert!(bands.iter().all(|(_, swing)| even(*swing)), "{bands:?}");
}

#[test]
fn strokes_add_detail_but_never_coarsen_what_is_there() {
    for tool in [
        DeformationType::Push,
        DeformationType::ClayStrips,
        DeformationType::Smooth,
    ] {
        let mut mesh = even_sphere(100);
        let faces = mesh.total_face_count();
        let mut pipeline = pipeline(preset(tool, 0.3), true);
        // Five times the edges of the sphere.
        pipeline.config.tessellation_config.target_length = 0.15;
        stroke(&mut pipeline, &mut mesh, &path(tool, 12), plain());
        assert_eq!(mesh.total_face_count(), faces, "{tool:?}");
    }
}

#[test]
fn slivers_squeezed_by_a_stroke_are_removed() {
    let mut mesh = even_sphere(100);
    let mut surface = mesh.surface();
    for p in &mut surface.positions {
        // Flat rows: a tenth as high as they are wide.
        p.y *= 0.1;
    }
    mesh = surface.into_chunks(mesh.config.clone()).unwrap();
    let faces = mesh.total_face_count();
    let mut pipeline = pipeline(preset(DeformationType::Push, 0.2), true);
    pipeline.config.tessellation_config.target_length = 0.04;
    pipeline.begin_stroke_with(1, input(Vec3::Z, Vec3::Z), plain());
    let result = pipeline.process_input(input(Vec3::Z, Vec3::Z), &mut mesh);
    assert!(result.tessellation.unwrap().edges_collapsed > 0);
    pipeline.end_stroke(&mut mesh);
    assert!(mesh.total_face_count() < faces);
    validate_sculpt_surface(&mesh).unwrap();
}
