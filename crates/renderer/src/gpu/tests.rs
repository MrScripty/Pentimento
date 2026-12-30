use super::*;
use crate::{Light, Lights, Material, Mesh, Scene};

fn layers(count: usize) -> Studio {
    let mut scene = Scene {
        materials: vec![Material::default()],
        ..Default::default()
    };
    for layer in 0..count {
        // Enough objects and enough faces per object for both hierarchies
        // to split, with original indices different from spatial order.
        let mut piece = Mesh {
            id: layer as u64,
            transform: glam::Affine3A::from_translation(Vec3::Z * layer as f32),
            ..Default::default()
        };
        for x in (0..12).rev() {
            let x = x as f32;
            piece
                .positions
                .extend([[x, 0., 0.], [x + 1., 0., 0.], [x, 1., 0.]]);
            piece.normals.extend([[0., 0., 1.]; 3]);
        }
        piece.indices = (0..piece.positions.len() as u32).collect();
        scene.meshes.push(piece);
    }
    let lights = Lights::default();
    Studio::new(scene, lights).unwrap()
}

#[test]
fn triangle_upload_respects_device_limit_at_exact_capacity() {
    let scene = layers(7);
    let limit = 7 * 12 * 48;
    let tree = tree::Tree::pack(&scene.index, &scene.objects, limit).unwrap();
    assert_eq!(tree.triangles.len(), 84);
    assert_eq!(
        tree::Tree::pack(&scene.index, &scene.objects, limit - 1)
            .err()
            .as_deref(),
        Some("The scene exceeds the GPU storage buffer limit")
    );
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn closest_hits_match_cpu_in_both_directions_and_after_buffer_reuse() {
    let scene = layers(7);
    let mut gpu = Intersector::new(&scene).unwrap();
    eprintln!("GPU closest hits on {}", gpu.name());
    let cases = [
        (Vec3::new(1.25, 0.5, 10.), -Vec3::Z),
        (Vec3::new(2.5, 0.25, -1.), Vec3::Z),
        (Vec3::new(5., 0., 1.5), Vec3::Z),
        (Vec3::new(-1., 0.25, 1.5), Vec3::Z),
        (Vec3::new(0.8, 0.9, 1.5), -Vec3::Z),
        (Vec3::new(3., 0.25, 0.5), Vec3::new(0.5, 0., 1.).normalize()),
    ]
    .map(|(origin, dir)| (origin, dir, f32::INFINITY));
    let expected = cases.map(|(origin, dir, distance)| {
        scene.index.nearest(origin, dir, distance, |i, max| {
            let hit = scene.objects[i as usize].surface.raycast(
                origin,
                dir,
                max,
                painting::FaceSides::Both,
            )?;
            Some((hit.t, (i as usize, hit.point)))
        })
    });
    let (object, first) = expected[0].unwrap();
    assert_eq!((object, first.face), (6, 10));
    assert_eq!(first.barycentric, Vec3::new(0.25, 0.25, 0.5));
    for count in [MAX_RAYS, 67, 1, 0] {
        let rays: Vec<_> = cases.iter().copied().cycle().take(count).collect();
        let hits = gpu.intersect(&rays).unwrap();
        assert_eq!(hits.len(), count);
        for (actual, expected) in hits.iter().zip(expected.iter().cycle()) {
            match (actual, expected) {
                (None, None) => {}
                (Some((a, p)), Some((b, q))) => {
                    assert_eq!((a, p.face), (b, q.face));
                    assert!(p.position.abs_diff_eq(q.position, 1e-5));
                    assert!(p.barycentric.abs_diff_eq(q.barycentric, 1e-5));
                }
                _ => panic!("GPU {actual:?}, CPU {expected:?}"),
            }
        }
    }
    assert_eq!(
        gpu.intersect(&vec![cases[0]; MAX_RAYS + 1]).unwrap_err(),
        "GPU ray batch exceeds capacity"
    );
    assert_eq!(
        Intersector::new(&layers(0))
            .unwrap()
            .intersect(&cases)
            .unwrap(),
        vec![None; cases.len()]
    );
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn analytic_shadows_stop_at_lamp_and_transmit_through_glass() {
    use super::super::{LightPath, Random};
    let mut scene = layers(2);
    let tint = Vec3::new(0.5, 0.25, 0.125);
    scene.materials[0].base_color = tint.extend(1.).to_array();
    scene.materials.push(Material::default());
    scene.objects[1].material = 1;
    let mut gpu = Intersector::new(&scene).unwrap();

    // Camera inside the gap looking up at z=1. The lamp is below the
    // second plane (z=0), then in front of it. Isolate this single lamp.
    let mut measure = |lamp_z: f32, glass: f32| {
        scene.lights = Box::new(Lights {
            environment: [0.; 3],
            sources: vec![Light::Point {
                position: [0.25, 0.25, lamp_z],
                color: [1.; 3],
                intensity: 10.,
                shadows: true,
            }],
        });
        scene.materials[0].transmission = glass;
        let mut path = LightPath {
            reflection_pdf: 0.,
            origin: Vec3::new(0.25, 0.25, 0.5),
            dir: Vec3::Z,
            random: Random(1),
            throughput: Vec3::ONE,
            radiance: Vec3::ZERO,
            depth: 0,
            alpha: 1.,
        };
        let hit = scene
            .visible(path.origin, path.dir, &mut path.random)
            .unwrap();
        let reference = scene.direct(&hit, &mut path);
        path.random = Random(1);
        let actual = gpu.wave(&scene, &mut [&mut path]).unwrap()[0].1;
        assert!(
            actual.abs_diff_eq(reference, 1e-6),
            "{actual} versus {reference}"
        );
        actual
    };
    assert_eq!(measure(-1., 0.), Vec3::ZERO);
    let through = measure(-1., 1.);
    assert!(through.min_element() > 0.);
    assert!((through.x / through.z - 4.).abs() < 1e-5);
    assert!(measure(0.25, 0.).min_element() > 0.);
}
