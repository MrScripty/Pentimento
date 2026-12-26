//! Quality and time of remeshing to four-sided faces, without a display.
//!
//! `cargo run -p sculpting --features bevy --release --example flow_profile --
//! <shape> <faces before> <faces after> [picture.ppm]`, with a shape from `shape()`
//! below. The picture shows the new faces. The settings are read from the environment:
//! `CURVATURE`, `ADAPT`, `LARGEST`, `EDGES`, `SHARP` and `DEVIATION`. With `KEEP`, a share, or
//! `TO`, a distance, the result is reduced again; with 0 faces wanted the shape itself is.
//! `PLAN=1` tells how long previews take while settings change.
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
        Cancel, ChunkedMesh, FlowSettings, GuideCurve, Operation, Original, Planner, Rebuild,
        ReduceSettings, SurfaceMesh, flow_from, reduce_from,
    };
    use std::collections::HashMap;
    use std::time::Instant;

    fn round(faces: usize) -> SurfaceMesh {
        let rings = ((faces as f32 / 4.0).sqrt() as u32).max(4);
        let source = Sphere::new(1.0).mesh().uv(rings * 2, rings);
        ChunkedMesh::from_bevy_mesh(&source).unwrap().surface()
    }

    fn wave(p: Vec3, scale: f32) -> f32 {
        let q = p * scale;
        (q.x + 1.3 * q.y).sin() * (q.y - 0.7 * q.z + 1.0).sin() + (q.z + q.x * 0.6).cos() * 0.5
    }

    /// The sides of a cube from -1 to 1, moved by a function.
    fn boxed(faces: usize, change: impl Fn(Vec3) -> Vec3) -> ChunkedMesh {
        let steps = ((faces as f32 / 12.0).sqrt() as u32).max(2);
        let mut places = HashMap::new();
        let mut surface = SurfaceMesh::default();
        for (normal, along, across) in [
            (Vec3::X, Vec3::Y, Vec3::Z),
            (Vec3::NEG_X, Vec3::Z, Vec3::Y),
            (Vec3::Y, Vec3::Z, Vec3::X),
            (Vec3::NEG_Y, Vec3::X, Vec3::Z),
            (Vec3::Z, Vec3::X, Vec3::Y),
            (Vec3::NEG_Z, Vec3::Y, Vec3::X),
        ] {
            let mut vertex = |i: u32, j: u32| {
                let share = |i: u32| i as f32 * 2.0 / steps as f32 - 1.0;
                let at = normal + along * share(i) + across * share(j);
                let key = at.to_array().map(|x| (x * 1e5).round() as i32);
                *places.entry(key).or_insert_with(|| {
                    surface.positions.push(change(at));
                    surface.normals.push(normal);
                    surface.positions.len() as u32 - 1
                })
            };
            for i in 0..steps {
                for j in 0..steps {
                    let [a, b, c, d] =
                        [(0, 0), (1, 0), (1, 1), (0, 1)].map(|(x, y)| vertex(i + x, j + y));
                    surface.triangles.extend([[a, b, c], [a, c, d]]);
                }
            }
        }
        let config = sculpting::ChunkConfig::for_faces(surface.triangles.len());
        surface.into_chunks(config).unwrap()
    }

    /// Edges of a cube that are rounded at the top and sharp at the bottom.
    fn partly_round(p: Vec3) -> Vec3 {
        let radius = 0.5 * ((p.y + 0.3) / 1.3).clamp(0.0, 1.0);
        let inner = p.clamp(Vec3::splat(radius - 1.0), Vec3::splat(1.0 - radius));
        inner + (p - inner).normalize_or_zero() * radius
    }

    fn shape(name: &str, faces: usize) -> (ChunkedMesh, Vec<GuideCurve>) {
        let import = |mesh: Mesh| ChunkedMesh::from_bevy_mesh(&mesh).unwrap();
        let bent = |change: &dyn Fn(Vec3) -> Vec3| {
            let mut surface = round(faces);
            surface.positions.iter_mut().for_each(|p| *p = change(*p));
            let config = sculpting::ChunkConfig::for_faces(faces);
            surface.into_chunks(config).unwrap()
        };
        let fine = |mesh: ChunkedMesh| {
            let mut mesh = mesh;
            while mesh.total_face_count() * 3 < faces {
                mesh = Operation::Subdivide.apply(&mesh).unwrap();
            }
            mesh
        };
        match name {
            "box" => (boxed(faces, partly_round), Vec::new()),
            // A flat box with a detailed place on top.
            "relief" => {
                let change = |p: Vec3| {
                    let from_middle = Vec2::new(p.x - 0.2, p.z - 0.2).length() / 0.6;
                    let share = (1.0 - from_middle * from_middle).max(0.0);
                    let height = 0.25 + 0.08 * wave(p, 9.0) + 0.025 * wave(p, 31.0);
                    p + Vec3::Y
                        * if p.y > 0.999 {
                            share * share * height
                        } else {
                            0.0
                        }
                };
                (boxed(faces, change), Vec::new())
            }
            "sphere" => (bent(&|p| p), Vec::new()),
            "cube" => (import(Cuboid::new(1.0, 1.0, 1.0).into()), Vec::new()),
            "torus" => {
                let rings = (faces as f32 / 4.0).sqrt() as usize;
                let torus = Torus::new(0.6, 1.4).mesh().major_resolution(rings * 2);
                (import(torus.minor_resolution(rings).build()), Vec::new())
            }
            "cylinder" | "spiral" => {
                let rings = (faces as f32 / 4.0).sqrt() as u32;
                let round = Cylinder::new(1.0, 4.0).mesh().resolution(rings * 2);
                let points = (0..=300).map(|i| {
                    let t = i as f32 / 300.0;
                    let angle = t * 4.0;
                    Vec3::new(angle.cos(), t * 3.4 - 1.7, angle.sin())
                });
                let guide = GuideCurve {
                    points: points.collect(),
                    radius: 5.0,
                    strength: 1.0,
                };
                let guides = if name == "spiral" {
                    vec![guide]
                } else {
                    vec![]
                };
                (import(round.segments(rings).build()), guides)
            }
            "noisy" => (
                bent(&|p| {
                    let relief = 0.12 * wave(p, 4.0) + 0.03 * wave(p, 17.0) + 0.006 * wave(p, 71.0);
                    p * Vec3::new(1.0, 1.5, 0.8) * (1.0 + relief)
                }),
                Vec::new(),
            ),
            "creature" => {
                let mut mesh = Sphere::new(1.0).mesh().uv(96, 48);
                for (at, size) in [
                    (Vec3::new(0.0, 1.2, 0.2), 0.55),
                    (Vec3::new(0.0, 1.15, 0.75), 0.22),
                    (Vec3::new(1.0, 0.4, 0.0), 0.35),
                    (Vec3::new(-1.0, 0.4, 0.0), 0.35),
                    (Vec3::new(1.4, 0.3, 0.1), 0.28),
                    (Vec3::new(-1.4, 0.3, 0.1), 0.28),
                    (Vec3::new(1.8, 0.25, 0.2), 0.24),
                    (Vec3::new(-1.8, 0.25, 0.2), 0.24),
                    (Vec3::new(0.45, -1.0, 0.0), 0.4),
                    (Vec3::new(-0.45, -1.0, 0.0), 0.4),
                    (Vec3::new(0.5, -1.5, 0.0), 0.35),
                    (Vec3::new(-0.5, -1.5, 0.0), 0.35),
                    (Vec3::new(0.35, 1.8, 0.1), 0.15),
                    (Vec3::new(-0.35, 1.8, 0.1), 0.15),
                ] {
                    let part = Sphere::new(size).mesh().uv(64, 32).translated_by(at);
                    mesh.merge(&part).unwrap();
                }
                let remesh = Operation::Remesh {
                    faces: (faces / 4).max(60_000),
                };
                let mut mesh = remesh.apply(&import(mesh)).unwrap();
                for _ in 0..12 {
                    let smooth = Operation::Filter {
                        filter: sculpting::Filter::Smooth,
                        amount: 1.0,
                    };
                    mesh = smooth.apply(&mesh).unwrap();
                }
                (fine(mesh), Vec::new())
            }
            other => panic!("unknown shape {other}"),
        }
    }

    pub fn main() {
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let number = |i: usize| arguments.get(i).and_then(|s| s.parse::<usize>().ok());
        let name = arguments.first().map_or("sphere", String::as_str);
        let (mesh, guides) = shape(name, number(1).unwrap_or(1_000_000));
        let value = |name: &str, or: f32| {
            let set = std::env::var(name).ok();
            set.and_then(|s| s.parse().ok()).unwrap_or(or)
        };
        let settings = FlowSettings {
            faces: number(2).unwrap_or(20_000),
            curvature: value("CURVATURE", 0.5),
            adapt: value("ADAPT", 0.0),
            largest: value("LARGEST", 8.0),
            sharp_edges: value("SHARP", 1.0) > 0.0,
            finer_at_edges: value("EDGES", 0.0) > 0.0,
            deviation: Some(value("DEVIATION", 0.0)).filter(|share| *share > 0.0),
            ..Default::default()
        };
        if value("PLAN", 0.0) > 0.0 {
            return plan(&mesh, settings, &guides);
        }
        let before = mesh.total_face_count();
        let start = Instant::now();
        let original = Original::of(&mesh).unwrap();
        let ready = start.elapsed().as_millis();
        let keep = value("KEEP", 0.0);
        let cancel = Cancel::default();
        let result = match keep > 0.0 || value("TO", 0.0) > 0.0 {
            false => flow_from(&original, &settings, &guides, &cancel),
            // From a remesh, if asked for, or from the triangles as they are.
            true => {
                let first = match number(2).unwrap_or(0) {
                    0 => Ok(original),
                    _ => flow_from(&original, &settings, &guides, &cancel)
                        .and_then(|made| Original::of(&made.mesh)),
                };
                let start = Instant::now();
                let reduce = ReduceSettings {
                    keep,
                    deviation: Some(value("TO", 0.0)).filter(|share| *share > 0.0),
                    quads: value("TRIANGLES", 0.0) == 0.0,
                };
                let made = first.and_then(|first| reduce_from(&first, &reduce, &cancel));
                println!("  reduced in {} ms", start.elapsed().as_millis());
                made
            }
        };
        let time = start.elapsed().as_millis() - ready;
        let (result, deviation) = match result {
            Ok(result) => (result.mesh.surface(), result.deviation),
            Err(error) => return println!("{name}: {error}"),
        };
        let polygons = result.polygons();
        let count = polygons.faces.len();
        let quads = polygons
            .faces
            .iter()
            .filter(|face| face[3] != u32::MAX)
            .count();
        let mut around = vec![0; result.positions.len()];
        for &v in polygons.faces.iter().flatten().filter(|v| **v != u32::MAX) {
            around[v as usize] += 1;
        }
        let four = around.iter().filter(|n| **n == 4).count();
        let mut wrong = HashMap::new();
        for n in around.iter().filter(|n| **n != 4) {
            *wrong.entry(*n).or_insert(0) += 1;
        }
        let mut wrong: Vec<_> = wrong.into_iter().collect();
        wrong.sort();
        println!(
            "{name}: {before} triangles to {count} faces of {}, {:.1}% four-sided, {:.1}% of vertices regular, {ready} + {time} ms, other vertices {wrong:?}",
            settings.faces,
            quads as f32 * 100.0 / count as f32,
            four as f32 * 100.0 / around.len() as f32,
        );
        let (mut square, mut corners) = (0, 0);
        for face in polygons.faces.iter().filter(|face| face[3] != u32::MAX) {
            let at = face.map(|v| result.positions[v as usize]);
            for i in 0..4 {
                let angle = (at[(i + 1) % 4] - at[i]).angle_between(at[(i + 3) % 4] - at[i]);
                corners += 1;
                square += usize::from((angle.to_degrees() - 90.0).abs() < 30.0);
            }
        }
        let mut sides: Vec<f32> = polygons
            .faces
            .iter()
            .flat_map(|face| {
                let count = if face[3] == u32::MAX { 3 } else { 4 };
                let at = |i: usize| result.positions[face[i % count] as usize];
                (0..count)
                    .map(move |i| at(i).distance(at(i + 1)))
                    .collect::<Vec<_>>()
            })
            .collect();
        sides.sort_by(f32::total_cmp);
        let side = |share: usize| sides[(sides.len() - 1) * share / 100];
        println!(
            "  {:.1}% of corners nearly square, long edges (99%) {:.1} times as long as short ones (1%), {:.4}% away",
            square as f32 * 100.0 / corners as f32,
            side(99) / side(1),
            deviation * 100.0,
        );
        if let Some(path) = arguments.get(3) {
            picture(path, &result, &polygons.faces);
        }
    }

    /// How long previews of changing settings take.
    fn plan(mesh: &ChunkedMesh, settings: FlowSettings, guides: &[GuideCurve]) {
        let cancel = Cancel::default();
        let start = Instant::now();
        let mut planner = Planner::new(mesh, &cancel).unwrap();
        let faces = mesh.total_face_count();
        println!(
            "{faces} triangles prepared in {} ms",
            start.elapsed().as_millis()
        );
        let mut run = |name: String, rebuild: Rebuild| {
            let start = Instant::now();
            let draft = planner.draft(&rebuild, 25_000, &cancel);
            let rough = start.elapsed().as_millis();
            let count = |mesh: &ChunkedMesh| mesh.total_face_count() - mesh.quad_count();
            let faces = match draft {
                Ok(Some(draft)) => count(&draft.mesh).to_string(),
                Ok(None) => "-".into(),
                Err(error) => error.to_string(),
            };
            let start = Instant::now();
            let made = planner.finished(&rebuild, &cancel);
            let whole = start.elapsed().as_millis();
            let made = made.map(|made| count(&made.mesh));
            println!("{name}: rough {rough} ms ({faces}), finished {whole} ms ({made:?})");
        };
        for faces in [5000, 5000, 6000, 20_000, 20_000, 25_000, 100_000] {
            let own = FlowSettings { faces, ..settings };
            run(
                format!("{faces} quads"),
                Rebuild::Flow(own, guides.to_vec()),
            );
        }
        for adapt in [0.5, 1.0] {
            let own = FlowSettings {
                adapt,
                faces: 20_000,
                ..settings
            };
            run(
                format!("20000 quads, adapt {adapt}"),
                Rebuild::Flow(own, guides.to_vec()),
            );
        }
        for (keep, quads) in [
            (0.5, true),
            (0.2, true),
            (0.05, true),
            (0.3, true),
            (0.2, false),
        ] {
            let own = ReduceSettings {
                keep,
                deviation: None,
                quads,
            };
            run(
                format!("reduced to {keep}, quads {quads}"),
                Rebuild::Reduce(own),
            );
        }
    }

    /// Draw the faces from the front with their edges.
    fn picture(path: &str, surface: &SurfaceMesh, faces: &[[u32; 4]]) {
        const SIZE: usize = 1400;
        let turn = Quat::from_rotation_x(0.45) * Quat::from_rotation_y(-0.6);
        let at: Vec<Vec3> = surface.positions.iter().map(|p| turn * *p).collect();
        let most = at
            .iter()
            .map(|p| p.xy().abs().max_element())
            .fold(0.0, f32::max);
        let scale = SIZE as f32 * 0.48 / most;
        let place = |v: u32| {
            let p = at[v as usize] * scale;
            Vec3::new(SIZE as f32 / 2.0 + p.x, SIZE as f32 / 2.0 - p.y, p.z)
        };
        let mut depth = vec![f32::NEG_INFINITY; SIZE * SIZE];
        let mut pixels = vec![[24u8; 3]; SIZE * SIZE];
        for face in faces {
            let count = if face[3] == u32::MAX { 3 } else { 4 };
            let own: Vec<Vec3> = face[..count].iter().map(|v| place(*v)).collect();
            for i in 1..count - 1 {
                let [a, b, c] = [own[0], own[i], own[i + 1]];
                let normal = (b - a).cross(c - a);
                let area = normal.z;
                let light = 0.35 + 0.6 * (-normal.normalize_or_zero().z).max(0.0);
                let low = a.min(b).min(c).max(Vec3::ZERO);
                let high = a.max(b).max(c).min(Vec3::splat(SIZE as f32 - 1.0));
                for y in low.y as usize..=high.y as usize {
                    for x in low.x as usize..=high.x as usize {
                        let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                        let part = |a: Vec3, b: Vec3| (b - a).xy().perp_dot(p - a.xy()) / area;
                        let w = Vec3::new(part(b, c), part(c, a), part(a, b));
                        let z = a.z * w.x + b.z * w.y + c.z * w.z;
                        if w.min_element() < 0.0 || z <= depth[y * SIZE + x] {
                            continue;
                        }
                        depth[y * SIZE + x] = z;
                        let edge = (0..count).map(|i| {
                            let (a, b) = (own[i].xy(), own[(i + 1) % count].xy());
                            (b - a).normalize_or_zero().perp_dot(p - a).abs()
                        });
                        let near = edge.fold(f32::MAX, f32::min);
                        let color = match (near < 0.8, count, area < 0.0) {
                            (true, ..) => Vec3::splat(0.05),
                            (_, _, false) => Vec3::new(1.0, 0.0, 1.0),
                            (_, 3, _) => Vec3::new(1.0, 0.45, 0.2) * light,
                            _ => Vec3::new(0.75, 0.8, 0.85) * light,
                        };
                        pixels[y * SIZE + x] = color.to_array().map(|c| (c * 255.0) as u8);
                    }
                }
            }
        }
        let mut file = format!("P6 {SIZE} {SIZE} 255\n").into_bytes();
        file.extend(pixels.into_iter().flatten());
        std::fs::write(path, file).unwrap();
    }
}
