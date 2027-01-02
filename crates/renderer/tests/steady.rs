//! Noise reduction for the pictures of an animation together. Pictures with many samples are
//! the reference.
#![cfg(not(target_arch = "wasm32"))]
use glam::{Affine3A, Quat, Vec3};
use pentimento_renderer::*;

const SIZE: u32 = 64;
const FRAMES: usize = 7;

/// What goes on in an animation.
#[derive(Clone, Copy, PartialEq)]
enum Plot {
    Rest,
    /// The camera passes a box that turns in its place.
    Passing,
    /// Somebody turns on the light.
    Switch,
}

fn block(id: u64, half: Vec3, at: Affine3A, material: usize) -> Mesh {
    let mut mesh = Mesh {
        id,
        transform: at,
        material,
        ..Default::default()
    };
    for axis in 0..3 {
        for side in [-1., 1.] {
            let normal = Vec3::AXES[axis] * side;
            let (u, v) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
            let first = mesh.positions.len() as u32;
            for (a, b) in [(-1., -1.), (side, -side), (1., 1.), (-side, side)] {
                let corner = (normal + u * a + v * b) * half;
                mesh.positions.push(corner.to_array());
                mesh.normals.push(normal.to_array());
            }
            mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        }
    }
    mesh
}

/// A box on a floor below a wide lamp, so that there are soft shadows.
fn shot(plot: Plot, frame: usize, samples: u32, device: RenderDevice) -> (Renderer, Job) {
    let part = frame as f32 - (FRAMES / 2) as f32;
    let (slide, turn) = match plot {
        Plot::Passing => (0.06 * part, 0.05 * part),
        _ => (0., 0.),
    };
    let lamp = match plot {
        Plot::Switch if part < 0. => 1.,
        _ => 5.,
    };
    let place =
        Affine3A::from_rotation_translation(Quat::from_rotation_y(0.5 + turn), Vec3::Y * 0.4);
    let paint = |base_color: [f32; 4]| Material {
        base_color,
        roughness: 0.9,
        ..Default::default()
    };
    let scene = Scene {
        meshes: vec![
            block(
                1,
                Vec3::new(4., 0.1, 4.),
                Affine3A::from_translation(Vec3::NEG_Y * 0.1),
                0,
            ),
            block(2, Vec3::new(0.4, 0.4, 0.4), place, 1),
            block(
                3,
                Vec3::new(0.7, 0.02, 0.7),
                Affine3A::from_translation(Vec3::new(0.8, 2.4, 0.3)),
                2,
            ),
        ],
        materials: vec![
            paint([0.6, 0.6, 0.6, 1.]),
            paint([0.8, 0.3, 0.2, 1.]),
            Material {
                emission: [lamp; 3],
                ..paint([0., 0., 0., 1.])
            },
        ],
        ..Default::default()
    };
    let job = Job {
        settings: RenderSettings {
            width: SIZE,
            height: SIZE,
            eye: [1.2 + slide, 1.3, 2.6],
            target: [slide, 0.35, 0.],
            vertical_fov: 40.,
            samples,
            bounces: 3,
            seed: 11 + frame as u32,
            denoise: true,
            ..Default::default()
        },
        device,
        ..Default::default()
    };
    (Renderer::new(scene, Lights::default()).unwrap(), job)
}

type Picture = Vec<[f32; 4]>;

/// The pictures with and without the others around them.
fn both(plot: Plot, samples: u32, device: RenderDevice) -> [Vec<Picture>; 2] {
    let mut steady = Steady::new(3);
    let mut out = [Vec::new(), Vec::new()];
    for frame in 0..FRAMES {
        let (mut renderer, job) = shot(plot, frame, samples, device);
        let alone = renderer.render(&job, |_, _| true).unwrap().unwrap();
        out[0].push(alone.pixels().collect());
        assert!(steady.trace(&mut renderer, &job, |_, _| true).unwrap());
        while let Some(frame) = steady.next(false).unwrap() {
            out[1].push(frame.pixels().collect());
        }
    }
    while let Some(frame) = steady.next(true).unwrap() {
        out[1].push(frame.pixels().collect());
    }
    assert_eq!(out[1].len(), FRAMES);
    out
}

fn truth(plot: Plot) -> Vec<Picture> {
    let one = |frame| {
        let (mut renderer, job) = shot(plot, frame, 1024, RenderDevice::Cpu);
        let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
        frame.pixels().collect()
    };
    (0..FRAMES).map(one).collect()
}

/// As a screen shows a pixel.
fn shown(pixel: &[f32; 4]) -> f32 {
    pixel[1].clamp(0., 1.).sqrt()
}

/// Pixels within surfaces. Along edges the rays of a pixel find one side or the other, which
/// no filter knows better.
fn inside(truth: &Picture) -> Vec<usize> {
    let size = SIZE as usize;
    let even = |i: &usize| {
        let (x, y) = (i % size, i / size);
        let near = |v: usize| v.saturating_sub(1)..=(v + 1).min(size - 1);
        let lights = near(y).flat_map(|y| near(x).map(move |x| shown(&truth[y * size + x])));
        let (low, high) = lights.fold((f32::MAX, 0f32), |(a, b), v| (a.min(v), b.max(v)));
        high - low < 0.06
    };
    (0..truth.len()).filter(even).collect()
}

fn mean_error(values: impl Iterator<Item = f32>) -> f32 {
    let (sum, count) = values.fold((0., 0), |(sum, n), v| (sum + v * v, n + 1));
    (sum / count.max(1) as f32).sqrt()
}

/// How far pictures are from the truth, and how much their errors change from one to the
/// next, which is seen as flicker.
fn judge(
    pictures: &[Picture],
    truth: &[Picture],
    inside: impl Fn(&Picture) -> Vec<usize>,
) -> [f32; 2] {
    let apart = |p: &Picture, t: &Picture| {
        mean_error(inside(t).into_iter().map(|i| shown(&p[i]) - shown(&t[i])))
    };
    let pairs = pictures.iter().zip(truth);
    let wrong = pairs.map(|(p, t)| apart(p, t)).sum::<f32>() / FRAMES as f32;
    let error = |frame: usize, i: usize| shown(&pictures[frame][i]) - shown(&truth[frame][i]);
    let pixels = (1..FRAMES).flat_map(|f| inside(&truth[f]).into_iter().map(move |i| (f, i)));
    [
        wrong,
        mean_error(pixels.map(|(f, i)| error(f, i) - error(f - 1, i))),
    ]
}

fn compare(plot: Plot, device: RenderDevice) -> [[f32; 2]; 2] {
    let truth = truth(plot);
    let all = both(plot, 16, device);
    let judged = all.each_ref().map(|all| judge(all, &truth, inside));
    let whole = all.map(|all| judge(&all, &truth, |p| (0..p.len()).collect()));
    eprintln!("surfaces {judged:?}, all {whole:?}");
    judged
}

#[test]
fn noise_at_rest_holds_still() {
    let [alone, together] = compare(Plot::Rest, RenderDevice::Cpu);
    assert!(together[0] < 0.75 * alone[0] && together[1] < 0.5 * alone[1]);
}

#[test]
fn noise_holds_still_on_what_moves() {
    let [alone, together] = compare(Plot::Passing, RenderDevice::Cpu);
    assert!(together[0] < 0.9 * alone[0] && together[1] < 0.6 * alone[1]);
}

/// Light from after the lamp is turned on must not be there before, nor the other way.
#[test]
fn sudden_light_is_sudden() {
    let truth = truth(Plot::Switch);
    let [alone, together] = both(Plot::Switch, 16, RenderDevice::Cpu);
    let pairs = truth[FRAMES / 2 - 1].iter().zip(&truth[FRAMES / 2]);
    let jump = pairs.map(|(a, b)| shown(b) - shown(a)).sum::<f32>() / truth[0].len() as f32;
    for frame in FRAMES / 2 - 1..=FRAMES / 2 {
        let error = |picture: &Picture| -> Vec<f32> {
            let pairs = picture.iter().zip(&truth[frame]);
            pairs.map(|(a, b)| shown(a) - shown(b)).collect()
        };
        let (a, t) = (error(&alone[frame]), error(&together[frame]));
        let whole = [&a, &t].map(|e| mean_error(e.iter().copied()));
        let leak = t.iter().sum::<f32>() / t.len() as f32;
        eprintln!("{frame}: {whole:?}, leak {leak} of {jump}");
        assert!(whole[1] < whole[0] && leak.abs() < 0.02 * jump);
    }
}

#[test]
#[ignore = "needs a graphics card"]
fn the_same_noise_is_taken_from_pictures_of_the_card() {
    let [alone, together] = compare(Plot::Passing, RenderDevice::Gpu);
    assert!(together[0] < 0.9 * alone[0] && together[1] < 0.6 * alone[1]);
}

#[test]
fn steady_pictures_need_guides_and_one_size() {
    let (mut renderer, mut job) = shot(Plot::Rest, 0, 2, RenderDevice::Cpu);
    let mut steady = Steady::new(1);
    assert!(steady.trace(&mut renderer, &job, |_, _| true).unwrap());
    assert!(!steady.trace(&mut renderer, &job, |_, _| false).unwrap());
    job.settings.width = 32;
    assert!(steady.trace(&mut renderer, &job, |_, _| true).is_err());
    job.settings.width = SIZE;
    job.settings.denoise = false;
    assert!(steady.trace(&mut renderer, &job, |_, _| true).is_err());
}
