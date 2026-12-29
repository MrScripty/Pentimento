use super::*;
use crate::normals::face_shares;
use crate::operations::{FACE_BYTES, FREE, Filter, MaskOperation, Operation};
use crate::{BrushInput, BrushPreset, ChunkConfig, SculptingPipeline, validate_sculpt_surface};
use bevy::prelude::{Cuboid, Mesh, Meshable, Plane3d, Sphere, Torus};
use glam::{DVec3, Quat};

fn import(mesh: impl Into<Mesh>) -> ChunkedMesh {
    ChunkedMesh::from_bevy_mesh(&mesh.into()).unwrap()
}

/// Closed, hard-edged, open and torus-like surfaces.
fn models() -> [ChunkedMesh; 4] {
    [
        import(Sphere::new(1.0).mesh().uv(24, 12)),
        import(Cuboid::new(2.0, 1.0, 1.0)),
        import(Plane3d::default().mesh().size(2.0, 2.0).subdivisions(5)),
        import(Torus::new(0.4, 1.0)),
    ]
}

/// Change levels and check that chunks and levels still fit together.
fn level(mesh: &ChunkedMesh, change: LevelChange) -> ChunkedMesh {
    let result = Operation::Level(change).apply(mesh).unwrap();
    validate_sculpt_surface(&result).unwrap();
    if let Some(levels) = &result.levels {
        assert!(levels.matches(&result));
        let mut steps = levels.steps(levels.current);
        let shown = levels.topology(&mut steps, levels.current);
        let uvs = levels.uvs(levels.current);
        for (chunk, places) in result.chunks.values().zip(&*levels.places) {
            for (face, corners) in chunk.mesh.triangles().iter().enumerate() {
                let face_there = shown.face(corners.map(|v| places[v as usize])).unwrap();
                assert_eq!(chunk.mesh.uvs().unwrap()[face], uvs[face_there as usize]);
            }
        }
    }
    result
}

fn go(mesh: &ChunkedMesh, to: usize) -> ChunkedMesh {
    level(mesh, LevelChange::Go(to))
}

fn with_levels_added(mesh: &ChunkedMesh, count: usize) -> ChunkedMesh {
    (0..count).fold(mesh.clone(), |mesh, _| level(&mesh, LevelChange::Add))
}

/// Move every vertex as a function of its position, as strokes might.
fn sculpt(mesh: &mut ChunkedMesh, change: impl Fn(Vec3) -> Vec3) {
    for chunk in mesh.chunks.values_mut() {
        for position in &mut chunk.mesh.positions {
            *position = change(*position);
        }
        chunk.recalculate_bounds();
        chunk.mark_moved();
    }
    mesh.recalculate_bounds();
}

/// A direction and length that differ from one position to the next.
fn jitter(at: Vec3) -> Vec3 {
    let mut hash = 0x9e37_79b9_7f4a_7c15u64;
    for value in at.to_array() {
        hash = (hash ^ u64::from(value.to_bits())).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        hash ^= hash >> 29;
    }
    Vec3::from([0, 21, 42].map(|shift| (hash >> shift & 0xffff) as f32 / 32768.0 - 1.0))
}

/// Positions in the numbering of the levels.
fn shape(mesh: &ChunkedMesh) -> Vec<Vec3> {
    mesh.levels.as_ref().unwrap().gather_shape(mesh).unwrap()
}

fn mask(mesh: &ChunkedMesh) -> Vec<f32> {
    let levels = mesh.levels.as_ref().unwrap();
    levels.gather(mesh, 0.0, |chunk, vertex| chunk.mask(vertex as u32))
}

fn farthest(a: &[Vec3], b: &[Vec3]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(a, b)| a.distance(*b))
        .fold(0.0, f32::max)
}

/// Root mean square of the lengths.
fn spread_of(changes: &[Vec3]) -> f32 {
    let sum: f32 = changes.iter().map(|change| change.length_squared()).sum();
    (sum / changes.len() as f32).sqrt()
}

#[test]
fn going_down_and_up_keeps_sharp_detail_borders_and_seams() {
    for model in models() {
        let mut high = with_levels_added(&model, 3);
        sculpt(&mut high, |at| at + jitter(at) * 0.04);
        let detailed = shape(&high);
        for lowest in 0..3 {
            let low = go(&high, lowest);
            assert_eq!(low.level(), lowest);
            assert_eq!(
                low.total_face_count(),
                model.total_face_count() << (2 * lowest)
            );
            let back = go(&low, 3);
            assert!(farthest(&shape(&back), &detailed) < 2e-6);
            // Rounding happens once, however often the level changes.
            assert_eq!(shape(&go(&go(&back, lowest), 3)), shape(&back));
        }
    }
}

#[test]
fn the_lowest_level_comes_back_with_its_hard_edges_and_coordinates() {
    for model in models() {
        let surface = |mesh: &ChunkedMesh| {
            let surface = mesh.surface();
            (
                surface.positions,
                surface.triangles,
                surface.uvs,
                surface.hard,
            )
        };
        let low = go(&with_levels_added(&model, 1), 0);
        assert_eq!(shape(&low), model.surface().positions);
        assert_eq!(surface(&low), surface(&model));
    }
}

#[test]
fn a_new_level_looks_like_the_subdivided_surface() {
    for mut model in models() {
        sculpt(&mut model, |at| at + jitter(at) * 0.05);
        let mut region = model.surface();
        region.mask = region
            .positions
            .iter()
            .map(|p| p.x.clamp(0.0, 1.0))
            .collect();
        let model = region.into_chunks(model.config.clone()).unwrap();
        let added = level(&model, LevelChange::Add);
        let subdivided = Operation::Subdivide.apply(&model).unwrap();
        assert!(farthest(&added.surface().positions, &subdivided.surface().positions) < 1e-6);
        assert_eq!(added.surface().mask, subdivided.surface().mask);
        assert_eq!(added.surface().uvs, subdivided.surface().uvs);
        assert_eq!(added.uv_layout, model.uv_layout);
    }
}

#[test]
fn detail_turns_with_the_shape_below() {
    for model in models() {
        let mut high = with_levels_added(&model, 2);
        sculpt(&mut high, |at| at + jitter(at) * 0.03);
        let detailed = shape(&high);
        let mut low = go(&high, 0);
        let turn = Quat::from_rotation_z(1.3) * Quat::from_rotation_x(2.0);
        let moved = |at: Vec3| turn * at + Vec3::new(3.0, 0.0, -1.0);
        sculpt(&mut low, moved);
        let expected: Vec<Vec3> = detailed.into_iter().map(moved).collect();
        assert!(farthest(&shape(&go(&low, 2)), &expected) < 1e-5);
    }
}

#[test]
fn bending_a_low_level_carries_the_relief_of_a_sheet_outward() {
    let sheet = import(Plane3d::default().mesh().size(2.0, 2.0).subdivisions(7));
    let mut high = with_levels_added(&sheet, 2);
    sculpt(&mut high, |at| match at.x.abs() < 0.9 && at.z.abs() < 0.9 {
        true => at + Vec3::Y * (0.01 * jitter(at).x),
        false => at,
    });
    let flat = shape(&high);
    let mut low = go(&high, 0);
    // Roll the sheet around the Z axis.
    let roll = |at: Vec3| {
        let (sin, cos) = at.x.sin_cos();
        Vec3::new(sin * (1.0 + at.y), cos * (1.0 + at.y), at.z)
    };
    sculpt(&mut low, roll);
    let smooth = {
        let mut plain = go(&with_levels_added(&sheet, 2), 0);
        sculpt(&mut plain, roll);
        shape(&go(&plain, 2))
    };
    for ((at, was), smooth) in shape(&go(&low, 2)).iter().zip(&flat).zip(&smooth) {
        let outward = Vec3::new(smooth.x, smooth.y, 0.0).normalize();
        let raised = (*at - *smooth).dot(outward);
        assert!((raised - was.y).abs() < 1.5e-3, "{raised} {}", was.y);
    }
}

#[test]
fn a_large_form_made_high_reaches_the_low_level_and_fine_grain_does_not() {
    let model = import(Sphere::new(1.0).mesh().uv(32, 16));
    let fresh = with_levels_added(&model, 2);
    let low = shape(&go(&fresh, 0));
    let bump = |at: Vec3| 0.5 * (-at.distance_squared(Vec3::Z) * 4.0).exp();
    let mut large = fresh.clone();
    sculpt(&mut large, |at| at + Vec3::Z * bump(at));
    let raised = shape(&go(&large, 0));
    for (at, raised) in low.iter().zip(&raised) {
        assert!((raised.z - at.z - bump(*at)).abs() < 0.05, "{at} {raised}");
    }
    let mut grained = fresh;
    let smooth = shape(&grained);
    sculpt(&mut grained, |at| at + jitter(at) * 0.02);
    let moved = |a: &[Vec3], b: &[Vec3]| -> f32 {
        let changes: Vec<Vec3> = a.iter().zip(b).map(|(a, b)| *a - *b).collect();
        spread_of(&changes)
    };
    let above = moved(&smooth, &shape(&grained));
    assert!(moved(&low, &shape(&go(&grained, 0))) < 0.35 * above);
}

#[test]
fn only_the_surface_near_a_change_moves_on_other_levels() {
    let model = import(Sphere::new(1.0).mesh().uv(64, 32));
    let fresh = with_levels_added(&model, 1);
    let low = shape(&go(&fresh, 0));
    let mut high = fresh;
    sculpt(&mut high, |at| match at.distance(Vec3::Z) < 0.05 {
        true => at * 1.1,
        false => at,
    });
    let changed = shape(&go(&high, 0));
    assert_ne!(low, changed);
    for (before, after) in low.iter().zip(&changed) {
        assert!(before == after || before.z > 0.0);
    }
}

/// The same level in chunks of another size.
fn divided(mesh: &ChunkedMesh, max_faces: usize) -> ChunkedMesh {
    let mut levels = (**mesh.levels.as_ref().unwrap()).clone();
    let level = levels.current;
    let mut steps = levels.steps(level);
    let surface = SurfaceMesh {
        positions: shape(mesh),
        normals: levels.gather(mesh, Vec3::Y, |chunk, vertex| chunk.normals[vertex]),
        triangles: levels.topology(&mut steps, level).triangles,
        uvs: levels.uvs(level),
        ..SurfaceMesh::default()
    };
    let config = ChunkConfig {
        min_faces: 1,
        target_faces: max_faces / 2,
        max_faces,
    };
    let (mut mesh, places) = surface.into_placed_chunks(config).unwrap();
    levels.places = Arc::new(places);
    mesh.levels = Some(Arc::new(levels));
    mesh
}

#[test]
fn chunks_do_not_matter_to_the_levels() {
    let model = import(Sphere::new(1.0).mesh().uv(24, 12));
    let layered = with_levels_added(&model, 2);
    let results = [60, 100_000].map(|max_faces| {
        let mut high = divided(&layered, max_faces);
        sculpt(&mut high, |at| at + jitter(at) * 0.03);
        let mut low = divided(&go(&high, 0), max_faces);
        sculpt(&mut low, |at| at * Vec3::new(1.0, 2.0, 1.0));
        (low.chunk_count(), shape(&go(&low, 2)))
    });
    assert!(results[0].0 > results[1].0);
    assert_eq!(results[0].1, results[1].1);
}

#[test]
fn deleting_levels_keeps_the_shown_surface_and_what_is_left() {
    for model in models() {
        let mut high = with_levels_added(&model, 3);
        sculpt(&mut high, |at| at + jitter(at) * 0.03);
        let detailed = shape(&high);
        let mut middle = go(&high, 1);

        // Everything above follows a change made just before.
        sculpt(&mut middle, |at| at + Vec3::Y);
        let lower = level(&middle, LevelChange::DeleteLower);
        assert_eq!((lower.level(), lower.level_count()), (0, 3));
        assert_eq!(shape(&lower), shape(&middle));
        let mut chunks = lower.chunks.values().zip(middle.chunks.values());
        assert!(chunks.all(|(a, b)| a.shares_data_with(b)));
        let raised: Vec<Vec3> = detailed.iter().map(|at| *at + Vec3::Y).collect();
        assert!(farthest(&shape(&go(&lower, 2)), &raised) < 1e-5);

        let higher = level(&middle, LevelChange::DeleteHigher);
        assert_eq!((higher.level(), higher.level_count()), (1, 2));
        assert_eq!(shape(&higher), shape(&middle));
        assert_eq!(go(&higher, 0).total_face_count(), model.total_face_count());
        let single = level(&higher, LevelChange::DeleteLower);
        assert!(single.levels.is_none());
        assert_eq!(
            level(&go(&high, 0), LevelChange::DeleteHigher).level_count(),
            1
        );
        assert!(level(&high, LevelChange::DeleteLower).levels.is_none());
    }
}

#[test]
fn masks_follow_between_levels_and_keep_fine_parts_that_did_not_change() {
    let mut high = with_levels_added(&import(Sphere::new(1.0).mesh().uv(24, 12)), 2);
    let paint = |mesh: &mut ChunkedMesh, value: &dyn Fn(Vec3, f32) -> f32| {
        for chunk in mesh.chunks.values_mut() {
            for vertex in 0..chunk.vertex_count() {
                let old = chunk.mesh.mask(vertex as u32);
                let value = value(chunk.mesh.positions[vertex], old);
                chunk.mesh.set_mask(vertex as u32, value);
            }
        }
        mesh.drop_empty_masks();
    };
    let speckled = |at: Vec3, _| f32::from(at.z > 0.0 && jitter(at).x > 0.0);
    paint(&mut high, &speckled);
    let painted = mask(&high);
    let mut low = go(&high, 0);
    assert_eq!(mask(&low), painted[..mask(&low).len()]);
    assert_eq!(mask(&go(&low, 2)), painted);

    // Masking the back on the low level leaves the speckles in front.
    paint(&mut low, &|at, old| if at.z < -0.3 { 1.0 } else { old });
    let back = go(&low, 2);
    for ((mask, was), at) in mask(&back).iter().zip(&painted).zip(shape(&back)) {
        if at.z > 0.05 {
            assert_eq!(mask, was);
        } else if at.z < -0.6 {
            assert_eq!(*mask, 1.0);
        }
    }

    let cleared = Operation::Mask(MaskOperation::Clear)
        .apply(&go(&back, 1))
        .unwrap();
    assert!(!go(&cleared, 2).is_masked());
    assert!(!go(&cleared, 0).is_masked());
}

#[test]
fn a_coarse_sculpt_reopens_when_its_unseen_detail_cannot_be_displayed_yet() {
    let high = with_levels_added(&import(Cuboid::new(1.0, 2.0, 3.0)), 3);
    let low = go(&high, 0);
    let budget = low.total_face_count() as u64 * FACE_BYTES;
    FREE.set(Some(budget));
    let opened = ChunkedMesh::from_data(low.data()).unwrap();
    assert!(opened.same_authoritative_state(&low));
    let change = Operation::Level(LevelChange::Go(3));
    assert!(matches!(
        change.apply(&opened),
        Err(OperationError::Memory(_))
    ));
    assert!(matches!(
        relief(&opened, 3, 0),
        Err(OperationError::Memory(_))
    ));
    assert!(
        ChunkedMesh::from_data(high.data())
            .err()
            .unwrap()
            .contains("memory")
    );
    FREE.set(None);
    assert!(
        change
            .apply(&opened)
            .unwrap()
            .same_authoritative_state(&go(&low, 3))
    );
}

#[test]
fn a_surface_too_large_gets_no_level_and_unknown_levels_are_refused() {
    let mesh = import(Sphere::new(1.0).mesh().uv(24, 12));
    let refused = |mesh: &ChunkedMesh, change| Operation::Level(change).apply(mesh).err();
    let unknown = Some(OperationError::NoLevel);
    assert_eq!(refused(&mesh, LevelChange::Go(1)), unknown);
    assert_eq!(refused(&mesh, LevelChange::DeleteLower), unknown);
    let mesh = with_levels_added(&mesh, 2);
    assert_eq!(refused(&mesh, LevelChange::Go(3)), unknown);
    assert_eq!(relief(&mesh, 3, 0).err(), unknown);
    assert_eq!(relief(&mesh, 1, 2).err(), unknown);
    let large = import(Sphere::new(1.0).mesh().uv(1500, 750));
    // Room for one more level but not for two.
    let free = large.total_face_count() as u64 * 8 * FACE_BYTES;
    FREE.set(Some(free));
    let low = go(&level(&large, LevelChange::Add), 0);
    let refusal = refused(&low, LevelChange::Add);
    assert!(
        matches!(refusal, Some(OperationError::Memory(shortage))
            if shortage.free == free && shortage.needed == 2 * free),
        "{refusal:?}"
    );
}

#[test]
fn strokes_keep_the_triangles_and_history_brings_back_every_level() {
    let mut mesh = import(Sphere::new(1.0).mesh().uv(48, 24));
    let mut pipeline = SculptingPipeline::new(BrushPreset {
        radius: 0.4,
        strength: 0.3,
        ..BrushPreset::push()
    });
    pipeline.reset_history(0, &mut mesh, None).unwrap();
    assert!(pipeline.config.tessellation_enabled);
    let stroke = |pipeline: &mut SculptingPipeline, mesh: &mut ChunkedMesh| {
        let faces = mesh.total_face_count();
        let input = |x: f32| BrushInput {
            position: Vec3::new(x, 0.0, (1.0 - x * x).sqrt()),
            normal: Vec3::Z,
            pressure: 1.0,
            timestamp_ms: 0,
        };
        pipeline.begin_stroke(0, input(0.0));
        for x in [0.0, 0.1, 0.2] {
            assert!(pipeline.process_input(input(x), mesh).rejected.is_none());
        }
        assert!(pipeline.end_stroke(mesh).rejected.is_none());
        assert_eq!(mesh.total_face_count(), faces);
    };
    let mut states = vec![mesh.clone()];
    let change =
        |pipeline: &mut SculptingPipeline, mesh: &mut ChunkedMesh, operation: Operation| {
            let result = operation.apply(mesh).unwrap();
            pipeline.install(mesh, result).unwrap();
        };
    change(&mut pipeline, &mut mesh, Operation::Level(LevelChange::Add));
    states.push(mesh.clone());
    stroke(&mut pipeline, &mut mesh);
    states.push(mesh.clone());
    change(
        &mut pipeline,
        &mut mesh,
        Operation::Level(LevelChange::Go(0)),
    );
    states.push(mesh.clone());
    stroke(&mut pipeline, &mut mesh);
    states.push(mesh.clone());
    // After a stroke there is something new to show, before it there was not.
    assert_eq!(pipeline.step_to_level(&mesh, 1), None);
    let filter = Filter::Smooth;
    change(
        &mut pipeline,
        &mut mesh,
        Operation::Filter {
            filter,
            amount: 0.5,
        },
    );
    assert_eq!(mesh.level_count(), 2);
    states.push(mesh.clone());
    change(
        &mut pipeline,
        &mut mesh,
        Operation::Level(LevelChange::Go(1)),
    );
    states.push(mesh.clone());
    assert_eq!(pipeline.step_to_level(&mesh, 0), Some(false));
    assert_eq!(pipeline.step_to_level(&mesh, 1), None);
    change(&mut pipeline, &mut mesh, Operation::Decimate { ratio: 0.5 });
    assert_eq!(mesh.level_count(), 1);
    assert!(pipeline.history_notice().unwrap().contains("levels"));

    while let Some(state) = states.pop() {
        assert!(pipeline.restore_history(&mut mesh, false).unwrap());
        assert!(mesh.same_authoritative_state(&state));
    }
    let mut steps = 0;
    while pipeline.restore_history(&mut mesh, true).unwrap() {
        steps += 1;
        if steps == 2 {
            assert_eq!(pipeline.step_to_level(&mesh, 0), Some(true));
        }
    }
    assert_eq!((steps, mesh.level_count()), (7, 1));
}

#[test]
fn levels_read_back_exactly_and_damage_is_refused() {
    let mut high = with_levels_added(&import(Cuboid::new(1.0, 2.0, 3.0)), 3);
    sculpt(&mut high, |at| at + jitter(at) * 0.02);
    let mut middle = go(&high, 2);
    for chunk in middle.chunks.values_mut() {
        for vertex in 0..chunk.vertex_count() as u32 {
            chunk.mesh.set_mask(vertex, 0.5);
        }
    }
    let middle = go(&go(&middle, 3), 2);
    for mesh in [&high, &middle, &go(&middle, 0)] {
        let read = ChunkedMesh::from_data(mesh.data()).unwrap();
        assert!(read.same_authoritative_state(mesh));
        assert!(go(&read, 1).same_authoritative_state(&go(mesh, 1)));
    }
    let levels = middle.levels.as_ref().unwrap();
    let good = levels.data();
    assert!(Levels::from_data(good.clone(), &middle).is_ok());
    let edits: [fn(&mut LevelData); 19] = [
        |data| data.current = 1,
        |data| data.current = 9,
        |data| data.positions[0][0] = f32::NAN,
        |data| {
            data.positions.push([0.0; 3]);
            data.normals.push([0.0; 3]);
            data.hard.push(0);
        },
        |data| data.normals.truncate(3),
        |data| data.hard.truncate(3),
        |data| data.uvs.truncate(3),
        |data| data.uvs[0][5] = f32::INFINITY,
        |data| data.triangles[0][0] = u32::MAX,
        |data| data.triangles[0] = data.triangles[1],
        |data| data.triangles[0].swap(0, 1),
        |data| data.triangles[0].rotate_left(1),
        |data| data.sizes.clear(),
        |data| data.sizes.resize(40, [0, 0]),
        |data| data.sizes[3][0] = usize::MAX,
        |data| data.details[10][1] = f32::NAN,
        |data| data.masks[4] = 2.0,
        |data| data.places.swap(0, 1),
        |data| data.places[0] = u32::MAX,
    ];
    for (index, edit) in edits.into_iter().enumerate() {
        let mut data = good.clone();
        edit(&mut data);
        assert!(Levels::from_data(data, &middle).is_err(), "edit {index}");
    }
}

#[test]
fn relief_is_the_signed_height_over_a_lower_level() {
    let model = import(Sphere::new(1.0).mesh().uv(24, 12));
    let mut high = with_levels_added(&model, 2);
    for level in 0..=2 {
        let relief = relief(&high, 2, level).unwrap();
        assert!(relief.heights.iter().all(|height| *height == 0.0));
        assert_eq!(relief.lower.uvs.len(), high.total_face_count());
    }
    sculpt(&mut high, |at| at * (1.0 + 0.02 * jitter(at).x));
    let measured = relief(&high, 2, 0).unwrap();
    let detailed = shape(&high);
    let mut signs = [0; 2];
    for ((at, normal), (height, wanted)) in (measured.lower.positions.iter())
        .zip(&measured.lower.normals)
        .zip(measured.heights.iter().zip(&detailed))
    {
        assert!((*at + *normal * *height).distance(*wanted) < 0.01);
        assert!(normal.dot(*at) > 0.0);
        signs[usize::from(*height > 0.0)] += 1;
    }
    assert!(signs.iter().all(|count| *count > 100), "{signs:?}");
    // The surface itself is left alone, and the lower level is the one it would show.
    assert_eq!(high.level(), 2);
    let low = shape(&go(&high, 1));
    let same_level = relief(&high, 1, 1).unwrap();
    assert_eq!(same_level.lower.positions, low);
    let single = relief(&model, 0, 0).unwrap();
    assert_eq!(single.lower.triangles, model.surface().triangles);
}

#[test]
fn undo_steps_count_the_arrays_of_changed_levels() {
    let mesh = with_levels_added(&import(Sphere::new(1.0).mesh().uv(24, 12)), 2);
    let alone = mesh.retained_bytes();
    assert!(mesh.unshared_bytes(&mesh) < alone / 20);
    let mut moved = mesh.clone();
    sculpt(&mut moved, |at| at * 2.0);
    let low = go(&moved, 0);
    let vertices = mesh.total_vertex_count() * size_of::<Vec3>();
    assert!(low.unshared_bytes(&moved) > vertices);
}

#[test]
fn a_finer_level_is_numbered_and_connected_as_from_its_triangles() {
    for model in models() {
        let surface = model.surface();
        let mut mesh = Topology::of(surface.positions.len(), surface.triangles).unwrap();
        for _ in 0..2 {
            assert!(mesh.has_single_fans());
            let edges = mesh.edges();
            let (vertices, faces) = (mesh.vertices, mesh.triangles.len());
            mesh = Step::new(mesh).refine();
            assert_eq!(mesh.vertices, vertices + edges);
            assert_eq!(mesh.edges(), edges * 2 + faces * 3);
            let again = Topology::of(mesh.vertices, mesh.triangles.clone()).unwrap();
            assert_eq!(mesh, again);
        }
    }
}

#[test]
fn a_shift_passes_to_the_level_below_whole_and_grain_mostly_stays_behind() {
    for model in models() {
        let surface = model.surface();
        let step = Step::new(Topology::of(surface.positions.len(), surface.triangles).unwrap());
        let count = step.round(&surface.positions).len();
        let shift = Vec3::new(3.0, -1.0, 0.5);
        for change in step.fit(&vec![shift; count]) {
            assert!(change.distance(shift) < 1e-5);
        }
        let grain: Vec<Vec3> = (0..count).map(|i| jitter(Vec3::splat(i as f32))).collect();
        assert!(spread_of(&step.fit(&grain)) < 0.7 * spread_of(&grain));
    }
}

#[test]
fn normals_are_those_of_the_faces_weighted_by_angle() {
    for model in models() {
        let surface = model.surface();
        let mesh = Topology::of(surface.positions.len(), surface.triangles).unwrap();
        let mut sums = vec![DVec3::ZERO; mesh.vertices];
        for corners in &mesh.triangles {
            let shares = face_shares(corners.map(|v| surface.positions[v as usize]));
            for (corner, share) in corners.iter().zip(shares) {
                sums[*corner as usize] += share.as_dvec3();
            }
        }
        let normals = mesh.normals(&surface.positions, |_| Vec3::ZERO);
        for (normal, sum) in normals.iter().zip(sums) {
            assert_eq!(*normal, sum.normalize().as_vec3());
        }
    }
}

#[test]
fn four_sided_faces_stay_four_sided_on_every_level() {
    let settings = crate::FlowSettings {
        faces: 200,
        ..Default::default()
    };
    let model = import(Sphere::new(1.0).mesh().uv(48, 24));
    let quads = crate::flow(&model, &settings, &[]).unwrap();
    let count = quads.quad_count();
    assert!(count > 100);
    // `level` compares texture coordinates, which this surface does not have.
    let change = |mesh: &ChunkedMesh, change| Operation::Level(change).apply(mesh).unwrap();
    let mut high = change(&change(&quads, LevelChange::Add), LevelChange::Add);
    assert_eq!(high.quad_count(), count * 16);
    sculpt(&mut high, |at| at + jitter(at) * 0.001);
    let middle = change(&high, LevelChange::Go(1));
    assert_eq!(middle.quad_count(), count * 4);
    let read = ChunkedMesh::from_data(middle.data()).unwrap();
    assert!(read.same_authoritative_state(&middle));
    assert_eq!(change(&read, LevelChange::Go(0)).quad_count(), count);
    let shortened = change(&read, LevelChange::DeleteLower);
    assert_eq!(
        change(&shortened, LevelChange::Go(1)).quad_count(),
        count * 16
    );
    let mut damaged = middle.levels.as_ref().unwrap().data();
    damaged.diagonals[0] = 4;
    assert!(Levels::from_data(damaged, &middle).is_err());
}
