//! Blur of moving meshes and cameras. An open shutter collects the average of what it sees
//! at each moment, so many pictures at rest are the reference.
#![cfg(not(target_arch = "wasm32"))]
use glam::{Affine3A, Quat, Vec3};
use pentimento_renderer::*;
use std::collections::BTreeMap;

const SIZE: u32 = 24;

fn quad(id: u64, corners: [[f32; 3]; 4], material: usize) -> Mesh {
    Mesh {
        id,
        positions: corners.to_vec(),
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        indices: vec![0, 1, 2, 0, 2, 3],
        material,
        ..Default::default()
    }
}

fn square(id: u64, half: f32, material: usize) -> Mesh {
    let (a, b) = (-half, half);
    quad(
        id,
        [[a, a, 0.], [b, a, 0.], [b, b, 0.], [a, b, 0.]],
        material,
    )
}

fn job(device: RenderDevice, samples: u32) -> Job {
    Job {
        settings: RenderSettings {
            width: SIZE,
            height: SIZE,
            eye: [0., 0., 4.],
            target: [0.; 3],
            vertical_fov: 40.,
            samples,
            bounces: 2,
            denoise: false,
            ..Default::default()
        },
        device,
        ..Default::default()
    }
}

fn shoot(renderer: &mut Renderer, job: &Job) -> Vec<[f32; 4]> {
    let frame = renderer.render(job, |_, _| true).unwrap().unwrap();
    frame.pixels().collect()
}

fn mean(pixels: &[[f32; 4]]) -> [f32; 4] {
    let sum = pixels.iter().fold([0f64; 4], |mut sum, p| {
        sum.iter_mut().zip(p).for_each(|(s, v)| *s += f64::from(*v));
        sum
    });
    sum.map(|s| (s / pixels.len() as f64) as f32)
}

/// A panel passes the middle of the picture. It covers each place for as long as it is there.
#[test]
fn a_passing_panel_covers_a_pixel_for_its_share_of_the_time() {
    let mut panel = square(1, 0.25, 0);
    panel.transform = Affine3A::from_translation(Vec3::NEG_X);
    let later = [Vec3::ZERO, Vec3::X].map(|at| Move {
        transform: Affine3A::from_translation(at),
        ..Default::default()
    });
    panel.moves = later.to_vec();
    let scene = Scene {
        meshes: vec![panel],
        materials: vec![Material {
            unlit: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut renderer = Renderer::new(scene, Lights::default()).unwrap();
    let mut job = job(RenderDevice::Cpu, 4096);
    job.settings.transparent = true;
    let pixels = shoot(&mut renderer, &job);
    let at = |x: u32, y: u32| pixels[(y * SIZE + x) as usize][3];
    // Half a metre wide at two metres each time.
    assert!((at(12, 12) - 0.25).abs() < 0.03, "{}", at(12, 12));
    assert!((at(8, 12) - 0.25).abs() < 0.03, "{}", at(8, 12));
    assert_eq!(at(12, 2), 0.);
    assert_eq!(at(0, 12), 0.);
}

#[test]
fn a_camera_that_passes_sees_what_passes_a_camera() {
    let way = Vec3::new(0.8, 0.3, -0.5);
    let scene = |moves: bool| {
        let mut ball = square(1, 0.6, 0);
        ball.transform = Affine3A::from_rotation_y(0.4);
        if moves {
            ball.moves = vec![Move {
                transform: Affine3A::from_translation(-way) * ball.transform,
                ..Default::default()
            }];
        }
        Scene {
            meshes: vec![ball],
            materials: vec![Material::default()],
            ..Default::default()
        }
    };
    let mut still = job(RenderDevice::Cpu, 256);
    still.view.aperture = Some(4.);
    let mut travels = still.clone();
    let end = |place: [f32; 3]| (Vec3::from(place) + way).to_array();
    travels.view.end = Some(Stance {
        eye: end(still.settings.eye),
        target: end(still.settings.target),
        vertical_fov: None,
        focus: None,
    });
    let render = |moves, job: &Job| {
        let mut renderer = Renderer::new(scene(moves), Lights::default()).unwrap();
        shoot(&mut renderer, job)
    };
    let (a, b) = (render(true, &still), render(false, &travels));
    assert_ne!(a, render(false, &still));
    for (a, b) in a.iter().zip(&b) {
        // A ray that touches an edge may fall on either side.
        assert!((a[0] - b[0]).abs() < 0.02, "{a:?} {b:?}");
    }
    travels.view.end = Some(Stance {
        eye: [0., 0., -4.],
        target: [0.; 3],
        vertical_fov: None,
        focus: None,
    });
    let mut renderer = Renderer::new(scene(false), Lights::default()).unwrap();
    assert!(
        renderer.render(&travels, |_, _| true).is_err(),
        "through it"
    );
}

/// A panel that glows turns, grows and comes nearer over a shiny floor, beside a wall with a
/// pattern that belongs to it and another that bends.
fn stage(now: Option<f32>) -> Renderer {
    let (a, y) = (3., -0.9);
    let floor = [[-a, y, a], [a, y, a], [a, y, -a], [-a, y, -a]];
    let place = |t: f32| {
        Affine3A::from_scale_rotation_translation(
            Vec3::splat(1. + 1.5 * t),
            Quat::from_rotation_y(0.5 * t),
            Vec3::new(-0.8 + 0.5 * t, 0.2, 0.3 * t),
        )
    };
    let wall = |t: f32| Affine3A::from_translation(Vec3::new(0.9, 0.2 + 0.8 * t, -0.4));
    // The matrices between two places are those that a mesh passes on its straight way.
    let between = |of: &dyn Fn(f32) -> Affine3A, t: f32| {
        let (step, part) = if t < 0.5 {
            (0., 2. * t)
        } else {
            (0.5, 2. * t - 1.)
        };
        let (a, b) = (of(step), of(step + 0.5));
        Affine3A {
            matrix3: a.matrix3 * (1. - part) + b.matrix3 * part,
            translation: a.translation * (1. - part) + b.translation * part,
        }
    };
    let bend = |t: f32| {
        let corner = [0.8, 0.9, 0.5 * t];
        [
            [-0.2, 0.3, -0.5],
            [0.8, 0.3, -0.5],
            corner,
            [-0.2, 0.9, -0.5],
        ]
    };
    let meshes = [
        (square(2, 0.3, 1), &place as &dyn Fn(f32) -> Affine3A),
        (square(3, 0.4, 2), &wall),
    ];
    let mut all = vec![quad(1, floor, 0)];
    for (mut mesh, of) in meshes {
        mesh.transform = between(of, now.unwrap_or(0.));
        if now.is_none() {
            let later = [0.5, 1.].map(|t| Move {
                transform: of(t),
                ..Default::default()
            });
            mesh.moves = later.to_vec();
        }
        all.push(mesh);
    }
    let mut sheet = quad(4, bend(now.unwrap_or(0.)), 3);
    if now.is_none() {
        sheet.moves = vec![Move {
            positions: bend(1.).to_vec(),
            ..Default::default()
        }];
    }
    all.push(sheet);
    let plain = |base_color, roughness, metallic| Material {
        base_color,
        roughness,
        metallic,
        double_sided: true,
        ..Default::default()
    };
    let scene = Scene {
        meshes: all,
        materials: vec![
            plain([0.8, 0.8, 0.8, 1.], 0.35, 0.6),
            Material {
                emission: [3., 2., 1.],
                ..plain([0., 0., 0., 1.], 1., 0.)
            },
            plain([0.5, 0.5, 0.5, 1.], 1., 0.),
            plain([0.2, 0.4, 0.9, 1.], 0.6, 0.),
        ],
        ..Default::default()
    };
    let lights = Lights {
        environment: [0.1; 3],
        sources: vec![Light::Point {
            position: [0., 2., 2.],
            color: [1.; 3],
            intensity: 3.,
            shadows: true,
        }],
    };
    let mut renderer = Renderer::new(scene, lights).unwrap();
    let xml = r#"<?xml version="1.0"?><materialx version="1.39">
        <position name="p" type="vector3"><input name="space" type="string" value="object"/></position>
        <extract name="h" type="float"><input name="in" type="vector3" nodename="p"/><input name="index" type="integer" value="1"/></extract>
        <multiply name="m" type="float"><input name="in1" type="float" nodename="h"/><input name="in2" type="float" value="12"/></multiply>
        <sin name="s" type="float"><input name="in" type="float" nodename="m"/></sin>
        <combine3 name="c" type="color3"><input name="in1" type="float" nodename="s"/><input name="in2" type="float" value="0.2"/><input name="in3" type="float" value="0.1"/></combine3>
        <standard_surface name="shader" type="surfaceshader"><input name="base_color" type="color3" nodename="c"/><input name="specular" type="float" value="0"/></standard_surface>
        <surfacematerial name="Bands" type="material"><input name="surfaceshader" type="surfaceshader" nodename="shader"/></surfacematerial>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    renderer
        .set_materials(BTreeMap::from([(3, graph)]))
        .unwrap();
    renderer
}

/// The picture of an open shutter, and the average of pictures at many moments.
fn blurred_and_average(device: RenderDevice, samples: u32, moments: u32) -> [Vec<[f32; 4]>; 2] {
    let blurred = shoot(&mut stage(None), &job(device, samples));
    let mut sum = vec![[0f32; 4]; blurred.len()];
    for i in 0..moments {
        let mut job = job(device, samples / moments);
        job.settings.seed = 100 + i;
        let now = (i as f32 + 0.5) / moments as f32;
        for (sum, p) in sum.iter_mut().zip(shoot(&mut stage(Some(now)), &job)) {
            sum.iter_mut()
                .zip(p)
                .for_each(|(s, v)| *s += v / moments as f32);
        }
    }
    [blurred, sum]
}

/// Means of the whole and of quarters of the pictures agree within this share.
fn agree(a: &[[f32; 4]], b: &[[f32; 4]], most: f32) {
    let quarter = |pixels: &[[f32; 4]], q: u32| {
        let inside = |i: u32| i % SIZE / (SIZE / 2) + 2 * (i / SIZE / (SIZE / 2)) == q;
        let part = (0..SIZE * SIZE).filter(|i| inside(*i));
        mean(&part.map(|i| pixels[i as usize]).collect::<Vec<_>>())
    };
    for q in 0..4 {
        let (a, b) = (quarter(a, q), quarter(b, q));
        for (a, b) in a.iter().zip(b) {
            assert!((a - b).abs() < most * b.max(0.05), "part {q}: {a} {b}");
        }
    }
}

#[test]
fn an_open_shutter_sees_the_average_of_all_moments() {
    let [blurred, average] = blurred_and_average(RenderDevice::Cpu, 1024, 32);
    agree(&blurred, &average, 0.02);
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn the_card_sees_the_same_movement() {
    let [blurred, average] = blurred_and_average(RenderDevice::Gpu, 8192, 32);
    agree(&blurred, &average, 0.01);
    let slow = shoot(&mut stage(None), &job(RenderDevice::Cpu, 2048));
    agree(&blurred, &slow, 0.01);
    // And with a camera that travels and zooms.
    let mut job = job(RenderDevice::Gpu, 8192);
    job.view.aperture = Some(2.);
    job.view.end = Some(Stance {
        eye: [1., 0.5, 3.5],
        target: [0.2, 0., 0.],
        vertical_fov: Some(50.),
        focus: Some(3.),
    });
    let fast = shoot(&mut stage(None), &job);
    (job.device, job.settings.samples) = (RenderDevice::Cpu, 2048);
    agree(&fast, &shoot(&mut stage(None), &job), 0.01);
}

#[test]
fn incomplete_movement_is_refused() {
    let scene = |step: Move, normals: bool| {
        let mut mesh = square(1, 1., 0);
        if normals {
            mesh.normals = vec![[0., 0., 1.]; 4];
        }
        mesh.moves = vec![step];
        Scene {
            meshes: vec![mesh],
            materials: vec![Material::default()],
            ..Default::default()
        }
    };
    let moved = |count: usize, normals: usize| Move {
        positions: vec![[1.; 3]; count],
        normals: vec![[0., 0., 1.]; normals],
        ..Default::default()
    };
    assert!(scene(moved(0, 0), true).validate().is_ok());
    assert!(scene(moved(4, 4), true).validate().is_ok());
    assert!(scene(moved(4, 0), false).validate().is_ok());
    assert!(scene(moved(4, 0), true).validate().is_err());
    assert!(scene(moved(3, 0), false).validate().is_err());
    let flat = Move {
        transform: Affine3A::from_scale(Vec3::new(1., 0., 1.)),
        ..Default::default()
    };
    assert!(scene(flat, false).validate().is_err());
}
