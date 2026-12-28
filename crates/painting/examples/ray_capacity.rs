//! Repeatable ray and memory comparison on the same four-million-triangle sheet.
//! Run each mode in its own process so peak RSS belongs to a single index.
use glam::Vec3;
use painting::{FaceSides, RayMesh, SurfaceHit, SurfaceMesh};
use std::time::Instant;

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "render".into());
    let (width, height) = (2000_u32, 1000_u32);
    let start = Instant::now();
    let vertices = (0..=height)
        .flat_map(|y| {
            (0..=width).map(move |x| {
                let (x, y) = (x as f32 / width as f32, y as f32 / height as f32);
                [x, y, 0.02 * (13. * x).sin() * (9. * y).cos()]
            })
        })
        .collect::<Vec<_>>();
    let uv = vertices.iter().map(|p| [p[0], p[1]]).collect::<Vec<_>>();
    let triangles = (0..height)
        .flat_map(|y| {
            (0..width).flat_map(move |x| {
                let a = y * (width + 1) + x;
                let b = a + width + 1;
                [[a, a + 1, b], [b, a + 1, b + 1]]
            })
        })
        .collect::<Vec<_>>();
    let prepared = Instant::now();
    let shoot: Box<dyn Fn(Vec3) -> Option<SurfaceHit>> = match mode.as_str() {
        "render" => {
            let mesh = RayMesh::new(
                vertices.into_iter().map(Vec3::from).collect(),
                triangles,
                uv,
            )
            .unwrap();
            Box::new(move |eye| mesh.raycast(eye, Vec3::NEG_Z, 2., FaceSides::Both))
        }
        "paint" => {
            let mesh =
                SurfaceMesh::new(&vertices, &uv, triangles.as_flattened().iter().copied()).unwrap();
            drop((vertices, uv, triangles));
            Box::new(move |eye| mesh.raycast(eye, Vec3::NEG_Z, 2., FaceSides::Both))
        }
        _ => panic!("Use render or paint"),
    };
    let built = Instant::now();
    let mut hits = 0;
    let mut depths = 0f64;
    for y in 0..256 {
        for x in 0..512 {
            let at = Vec3::new((x as f32 + 0.37) / 512., (y as f32 + 0.63) / 256., 1.);
            if let Some(hit) = shoot(at) {
                hits += 1;
                depths += hit.t as f64;
            }
        }
    }
    println!(
        "mode={mode} triangles={} input_ms={} build_ms={} rays_ms={} hits={hits} sum_t={depths:.8}",
        2 * width * height,
        prepared.duration_since(start).as_millis(),
        built.duration_since(prepared).as_millis(),
        built.elapsed().as_millis()
    );
    assert_eq!(hits, 131072);
}
