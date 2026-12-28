//! Times of the modeling core on wavy grids of quads; run with
//! `cargo run --locked -p painting --example poly_mesh_profile -- [side ...]`.
//! For individual concave outlines pass `--outlines [teeth ...]` instead.
use glam::Vec3;
use painting::poly_mesh::search::Finder;
use painting::poly_mesh::{Element, Links, Patched, PolyMesh, Selection, Topology};
use painting::poly_mesh::{import, pick, select, shading, tools};
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

fn grid(side: u32) -> PolyMesh {
    let point = |i: u32| {
        let (x, y) = ((i % (side + 1)) as f32, (i / (side + 1)) as f32);
        Vec3::new(x, y, (x * 0.1).sin() * (y * 0.07).cos()) / side as f32
    };
    let points = (0..(side + 1) * (side + 1)).map(point).collect();
    let faces: Vec<[u32; 4]> = (0..side * side)
        .map(|i| {
            let a = i / side * (side + 1) + i % side;
            [a, a + 1, a + side + 2, a + side + 1]
        })
        .collect();
    PolyMesh::from_polygons(points, faces.iter().map(|f| &f[..]), true).unwrap()
}

/// The median of five runs.
fn time<T>(faces: usize, what: &str, mut work: impl FnMut() -> T) -> T {
    let mut last = None;
    let mut times: Vec<f64> = (0..5)
        .map(|_| {
            let start = Instant::now();
            last = Some(black_box(work()));
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!("{faces},{what},{:.2}", times[2]);
    last.unwrap()
}

/// Each tooth adds four corners. The lower edge of every notch lies
/// on the same line, so a fan or a missing turn changes the filled area.
fn outlines(counts: impl Iterator<Item = String>) {
    use painting::poly_mesh::triangulate::{triangulate_outline, try_triangulate};
    let mut counts: Vec<usize> = counts
        .map(|s| s.parse().expect("number of teeth"))
        .collect();
    if counts.is_empty() {
        counts.extend([512, 2048, 8192, 16384]);
    }
    println!("corners,step,median_ms");
    for teeth in counts {
        let width = 3. * teeth as f32;
        let mut points = vec![Vec3::ZERO, Vec3::X * width, Vec3::new(width, 3., 0.)];
        for i in (0..teeth).rev() {
            let x = 3. * i as f32;
            points.extend(
                [(2., 3.), (2., 1.), (1., 1.), (1., 3.)].map(|(dx, y)| Vec3::new(x + dx, y, 0.)),
            );
        }
        points.push(Vec3::Y * 3.);
        for editing in [false, true] {
            let what = if editing { "edit" } else { "import" };
            let faces = time(points.len(), what, || {
                let mut triangles = Vec::with_capacity(points.len() - 2);
                if editing {
                    try_triangulate(&points, &mut triangles).unwrap();
                } else {
                    triangulate_outline(&points, |t| triangles.push(t.map(|i| i as u32))).unwrap();
                }
                triangles
            });
            assert_eq!(faces.len(), points.len() - 2);
            let area: f64 = faces
                .iter()
                .map(|face| {
                    let [a, b, c] = face.map(|i| points[i as usize].as_dvec3());
                    let signed = (b - a).cross(c - a).z;
                    assert!(signed > 0.);
                    signed / 2.
                })
                .sum();
            assert_eq!(area, 7. * teeth as f64);
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--outlines") {
        return outlines(std::env::args().skip(2));
    }
    let mut sides: Vec<u32> = std::env::args()
        .skip(1)
        .map(|s| s.parse().unwrap())
        .collect();
    if sides.is_empty() {
        sides = vec![316, 1000];
    }
    println!("faces,step,median_ms");
    for side in sides {
        let mesh = grid(side);
        let n = mesh.face_count();
        let links = Arc::new(time(n, "neighbours", || Links::new(&mesh)));
        let topology = Topology::new(&mesh, &links);
        let shown = time(n, "triangles for the renderer", || {
            shading::render(topology)
        });
        let input = || import::Triangles {
            positions: &shown.positions,
            normals: &shown.normals,
            uvs: &[],
            indices: &shown.indices,
        };
        let again = time(n, "polygons from triangles", || {
            import::polygons(input()).unwrap()
        });
        assert_eq!(again.vertex_count(), mesh.vertex_count());

        let middle = side * side / 2 + side / 2;
        let one = Selection::of(topology, Element::Face, [middle]);
        let all = Selection::all(topology, Element::Face);
        for (name, selection) in [("one face", &one), ("all faces", &all)] {
            time(n, &format!("extrude {name}"), || {
                let along = tools::Extrusion::Together;
                let patch = tools::extrude_faces(topology, selection, along, 0.01).unwrap();
                Patched::new(&mesh, &links, patch).unwrap()
            });
        }
        time(n, "bevel one face", || {
            let patch = tools::bevel(topology, &one, 0.1 / side as f32, 2).unwrap();
            Patched::new(&mesh, &links, patch).unwrap()
        });
        let edge = topology.edge_of(mesh.face_range(middle).start);
        time(n, "loop cut", || {
            let patch = tools::loop_cut(topology, edge, 1, 0.0).unwrap();
            Patched::new(&mesh, &links, patch).unwrap()
        });
        let mut finder = time(n, "search tree", || Finder::new(topology));
        let from = mesh.face_center(middle) + Vec3::Z;
        time(n, "face at a ray", || {
            pick::face_at(&finder, from, Vec3::NEG_Z).unwrap()
        });
        let patch = tools::extrude_faces(topology, &one, tools::Extrusion::Together, 0.01);
        let after = Patched::new(&mesh, &links, patch.unwrap()).unwrap();
        time(n, "follow extruded face", || {
            finder.follow(after.topology());
            finder.follow(topology);
        });
        time(n, "find edge loop", || select::edge_loop(topology, edge));
        if tools::subdivide(topology, &all, 1).is_err() {
            println!("{n},subdivide all,refused");
            continue;
        }
        time(n, "subdivide all", || {
            let patch = tools::subdivide(topology, &all, 1).unwrap();
            Patched::new(&mesh, &links, patch).unwrap()
        });
    }
}
