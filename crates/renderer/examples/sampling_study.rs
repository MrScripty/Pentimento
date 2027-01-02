//! Compare ways to spread the samples of an animation, by numbers and by eye.
//!
//! `cargo run --release -p pentimento-renderer --example sampling_study -- <folder> [samples]`
//! writes `index.html`, which plays all ways beside each other, and `results.json`.
//! Add `keep` to use the right pictures of an earlier run with `keep` again, `cpu` to go without a graphics card, and the name of a scene to see only that one.
//!
//! Every way gets the same time, by how often its paths turn. "Best possible" knows from many earlier tries how
//! far each pixel will be off, which nobody can know in practice. What lies between it and
//! the others is what a better guess, such as a trained model, could still gain.
use base64::Engine;
use glam::{Affine3A, Quat, Vec3};
use pentimento_renderer::*;
use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

const SIZE: [u32; 2] = [320, 180];
const FRAMES: usize = 9;
/// Samples of the pictures that count as right.
const TRUTH: u32 = 1024;
/// How often the best possible way tries.
const TRIES: u32 = 6;
const REACH: usize = 3;
const LARGE: u32 = 4;

type Picture = Vec<[f32; 4]>;

const SCENES: [(&str, &str); 5] = [
    ("box", "Soft shadows. The camera passes and the box turns."),
    (
        "fur",
        "Hair, which is thinner than a pixel. The ball turns.",
    ),
    (
        "grass",
        "Many thin blades with edges everywhere. The camera passes.",
    ),
    ("glass", "A glass and a metal ball. The camera passes."),
    ("fog", "A block of fog before a lamp. The camera passes."),
];

fn chance(i: u32, use_of: u32) -> f32 {
    let mut v = (i.wrapping_mul(0x9e37_79b9) ^ use_of.wrapping_mul(0x85eb_ca6b)).wrapping_add(7);
    for _ in 0..3 {
        v = (v ^ (v >> 15)).wrapping_mul(0x2c1b_3c6d);
        v ^= v >> 12;
    }
    (v >> 8) as f32 / (1 << 24) as f32
}

fn block(id: u64, half: Vec3, transform: Affine3A, material: usize) -> Mesh {
    let mut mesh = Mesh {
        id,
        transform,
        material,
        ..Default::default()
    };
    for axis in 0..3 {
        for side in [-1., 1.] {
            let normal = Vec3::AXES[axis] * side;
            let (u, v) = (Vec3::AXES[(axis + 1) % 3], Vec3::AXES[(axis + 2) % 3]);
            let first = mesh.positions.len() as u32;
            for (a, b) in [(-1., -1.), (side, -side), (1., 1.), (-side, side)] {
                mesh.positions
                    .push(((normal + u * a + v * b) * half).to_array());
            }
            mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        }
    }
    mesh
}

fn ball(id: u64, radius: f32, center: Vec3, material: usize) -> Mesh {
    let (around, up) = (96u32, 48u32);
    let transform = Affine3A::from_translation(center);
    let mut mesh = Mesh {
        id,
        transform,
        material,
        ..Default::default()
    };
    for j in 0..=up {
        for i in 0..=around {
            let (a, b) = (
                i as f32 / around as f32 * std::f32::consts::TAU,
                j as f32 / up as f32 * std::f32::consts::PI,
            );
            let normal = Vec3::new(a.cos() * b.sin(), b.cos(), -a.sin() * b.sin());
            mesh.positions.push((normal * radius).to_array());
            mesh.normals.push(normal.to_array());
        }
    }
    for j in 0..up {
        for i in 0..around {
            let a = j * (around + 1) + i;
            let b = a + around + 1;
            mesh.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    mesh
}

fn fur(id: u64, radius: f32, transform: Affine3A, material: usize) -> Mesh {
    let (count, points) = (12_000u32, 6u32);
    let mut mesh = Mesh {
        id,
        material,
        ..Default::default()
    };
    for i in 0..count {
        let (y, a) = (
            1. - 2. * (i as f32 + 0.5) / count as f32,
            i as f32 * 2.399_963,
        );
        let flat = (1. - y * y).max(0.).sqrt();
        let normal = Vec3::new(a.cos() * flat, y, a.sin() * flat);
        let aside = Vec3::new(chance(i, 0), chance(i, 1), chance(i, 2)) - 0.5;
        for j in 0..points {
            let part = j as f32 / (points - 1) as f32;
            let place =
                normal * (radius + 0.16 * part) + (aside * 0.12 - Vec3::Y * 0.05) * part * part;
            mesh.positions
                .push(transform.transform_point3(place).to_array());
        }
    }
    mesh.strands = Some(Strands {
        points: vec![points; count as usize],
        radii: vec![0.0025],
    });
    mesh
}

fn grass(id: u64, material: usize) -> Mesh {
    let mut mesh = Mesh {
        id,
        material,
        ..Default::default()
    };
    for i in 0..3000u32 {
        let root = Vec3::new(3.4 * chance(i, 0) - 1.7, 0., 2.6 * chance(i, 1) - 1.6);
        let (a, high) = (
            chance(i, 2) * std::f32::consts::TAU,
            0.2 + 0.25 * chance(i, 3),
        );
        let wide = Vec3::new(a.cos(), 0., a.sin()) * 0.008;
        let bend = Vec3::new(-a.sin(), 0., a.cos()) * 0.12 * chance(i, 4);
        let first = mesh.positions.len() as u32;
        let middle = root + bend * 0.3 + Vec3::Y * 0.6 * high;
        let corners = [
            root - wide,
            root + wide,
            middle - wide,
            middle + wide,
            root + bend + Vec3::Y * high,
        ];
        mesh.positions.extend(corners.map(|p| p.to_array()));
        mesh.indices
            .extend([0, 1, 2, 2, 1, 3, 2, 3, 4].map(|i| first + i));
    }
    mesh
}

fn paint(color: [f32; 3], roughness: f32) -> Material {
    Material {
        base_color: [color[0], color[1], color[2], 1.],
        roughness,
        double_sided: true,
        ..Default::default()
    }
}

fn shot(
    name: &str,
    frame: usize,
    samples: u32,
    seed: u32,
    device: RenderDevice,
) -> (Renderer, Job) {
    let part = frame as f32 - (FRAMES / 2) as f32;
    let still = name == "fur";
    let slide = if still { 0. } else { 0.05 * part };
    let turn = Quat::from_rotation_y(0.5 + 0.05 * part);
    let lamp = Affine3A::from_translation(Vec3::new(0.9, 2.4, 0.4));
    let mut materials = vec![
        paint([0.5, 0.5, 0.5], 0.9),
        Material {
            emission: [4.5, 4.2, 3.8],
            ..paint([0.; 3], 1.)
        },
    ];
    let floor = Affine3A::from_translation(Vec3::NEG_Y * 0.1);
    let mut meshes = vec![
        block(1, Vec3::new(5., 0.1, 5.), floor, 0),
        block(2, Vec3::new(0.6, 0.02, 0.6), lamp, 1),
    ];
    match name {
        "box" => {
            let place = Affine3A::from_rotation_translation(turn, Vec3::Y * 0.4);
            meshes.push(block(3, Vec3::splat(0.4), place, 2));
            materials.push(paint([0.7, 0.25, 0.15], 0.8));
        }
        "fur" => {
            let place = Affine3A::from_rotation_translation(turn, Vec3::Y * 0.6);
            meshes.push(ball(3, 0.4, Vec3::Y * 0.6, 2));
            meshes.push(fur(4, 0.4, place, 3));
            materials.push(paint([0.3, 0.16, 0.08], 0.8));
            materials.push(Material {
                ior: 1.55,
                ..paint([0.75, 0.5, 0.3], 0.3)
            });
        }
        "grass" => {
            meshes.push(grass(3, 2));
            materials.push(paint([0.2, 0.45, 0.1], 0.6));
        }
        "glass" => {
            meshes.push(ball(3, 0.4, Vec3::new(-0.5, 0.4, 0.2), 2));
            meshes.push(ball(4, 0.4, Vec3::new(0.5, 0.4, -0.2), 3));
            materials.push(Material {
                transmission: 1.,
                ior: 1.5,
                ..paint([1.; 3], 0.)
            });
            materials.push(Material {
                metallic: 1.,
                ..paint([0.9, 0.7, 0.4], 0.15)
            });
        }
        _ => {
            let place = Affine3A::from_translation(Vec3::Y * 0.5);
            meshes.push(block(3, Vec3::new(1.1, 0.48, 0.5), place, 2));
            meshes.push(block(
                4,
                Vec3::new(0.15, 0.6, 0.15),
                Affine3A::from_translation(Vec3::new(0.2, 0.6, -0.9)),
                3,
            ));
            materials.push(Material {
                fog: Some(Fog {
                    scattering: [1.6; 3],
                    absorption: [0.05; 3],
                    emission: [0.; 3],
                    anisotropy: 0.3,
                }),
                ..paint([1.; 3], 1.)
            });
            materials.push(paint([0.15, 0.3, 0.7], 0.5));
        }
    }
    let job = Job {
        settings: RenderSettings {
            width: SIZE[0],
            height: SIZE[1],
            eye: [0.6 + slide, 1.1, 3.],
            target: [slide, 0.45, 0.],
            vertical_fov: 36.,
            samples,
            bounces: 6,
            seed: seed.wrapping_mul(1000) + frame as u32,
            denoise: true,
            ..Default::default()
        },
        device,
        ..Default::default()
    };
    let scene = Scene {
        meshes,
        materials,
        ..Default::default()
    };
    let light = Lights {
        environment: [0.25, 0.3, 0.4],
        sources: Vec::new(),
    };
    (
        Renderer::new(scene, light).expect("the scene is valid"),
        job,
    )
}

#[derive(Default)]
struct Take {
    frames: Vec<Picture>,
    shown: Vec<Vec<u8>>,
    samples: Vec<Vec<u32>>,
    paths: u64,
}

/// An animation with the noise taken out of `reach` pictures to each side together.
fn film(
    name: &str,
    samples: u32,
    seed: u32,
    device: RenderDevice,
    reach: usize,
    spread: impl Fn(usize) -> Spread,
) -> Result<Take, String> {
    let mut steady = Steady::new(reach);
    let mut take = Take {
        frames: Vec::new(),
        shown: Vec::new(),
        samples: Vec::new(),
        paths: 0,
    };
    for frame in 0..FRAMES {
        let (mut renderer, job) = shot(name, frame, samples, seed, device);
        // The first picture also copies the scene to the card.
        if device == RenderDevice::Gpu {
            let mut job = job.clone();
            job.settings.samples = 1;
            renderer.render(&job, |_, _| true)?;
        }
        steady.spread(spread(frame));
        steady.trace(&mut renderer, &job, |_, _| true)?;
        take.samples.push(steady.samples().to_vec());
        while let Some(done) = steady.next(frame + 1 == FRAMES)? {
            take.paths += done.report.paths;
            take.frames.push(done.pixels().collect());
            take.shown.push(done.encode(OutputFormat::Png)?);
        }
    }
    Ok(take)
}

/// Seconds for a picture that is `LARGE` times as wide and high, for each way. In small
/// pictures, a few pixels with many samples would leave most of the card idle. All take
/// turns, and the shortest time of each counts, as other programs may be busy as well.
fn timed(name: &str, device: RenderDevice, ways: &[(u32, Spread)]) -> Result<Vec<f64>, String> {
    let mut all: Vec<Steady> = Vec::new();
    for (_, spread) in ways {
        let mut steady = Steady::new(REACH);
        steady.spread(spread.clone());
        all.push(steady);
    }
    let mut best = vec![f64::INFINITY; ways.len()];
    for frame in 0..REACH + 7 {
        for ((best, steady), (samples, _)) in best.iter_mut().zip(&mut all).zip(ways) {
            let (mut renderer, mut job) = shot(name, frame, *samples, 1, device);
            (job.settings.width, job.settings.height) = (SIZE[0] * LARGE, SIZE[1] * LARGE);
            let mut first = job.clone();
            first.settings.samples = 1;
            renderer.render(&first, |_, _| true)?;
            let begun = Instant::now();
            steady.trace(&mut renderer, &job, |_, _| true)?;
            if steady.next(false)?.is_some() {
                *best = best.min(begun.elapsed().as_secs_f64());
            }
        }
    }
    Ok(best)
}

/// Brightness on the screen with the curve of the saved pictures.
fn shown(pixel: &[f32; 4]) -> f32 {
    let light = 0.2126 * pixel[0] + 0.7152 * pixel[1] + 0.0722 * pixel[2];
    (light.max(0.) / (1. + light.max(0.))).powf(1. / 2.2)
}

/// Seen from some distance, neighboring pixels blend.
fn blend(values: &[f32]) -> Vec<f32> {
    let [width, height] = SIZE.map(|v| v as usize);
    let line = |from: &[f32], step: usize, along: fn(usize, usize) -> usize, most: usize| {
        let at = |i: usize| {
            let here = along(i, width);
            let (mut sum, mut all) = (0., 0.);
            for (k, weight) in [
                (-2i32, 0.0625),
                (-1, 0.25),
                (0, 0.375),
                (1, 0.25),
                (2, 0.0625),
            ] {
                let there = here as i32 + k;
                if (0..most as i32).contains(&there) {
                    sum += weight * from[(i as i32 + k * step as i32) as usize];
                    all += weight;
                }
            }
            sum / all
        };
        (0..from.len()).map(at).collect::<Vec<f32>>()
    };
    let across = line(values, 1, |i, w| i % w, width);
    line(&across, width, |i, w| i / w, height)
}

struct Judged {
    /// Root mean square error, in steps of a screen with 256 of them.
    error: f32,
    flicker: f32,
    /// That of the worst hundredth of all pixels.
    worst: f32,
    /// As seen from some distance.
    far: f32,
    map: Vec<f32>,
}

fn judge(take: &Take, truth: &Take) -> Judged {
    let errors: Vec<Vec<f32>> = take
        .frames
        .iter()
        .zip(&truth.frames)
        .map(|(a, b)| {
            a.iter()
                .zip(b)
                .map(|(a, b)| 255. * (shown(a) - shown(b)))
                .collect()
        })
        .collect();
    let blurred: Vec<Vec<f32>> = errors.iter().map(|e| blend(e)).collect();
    let count = errors[0].len();
    let change = |all: &[Vec<f32>]| -> Vec<f32> {
        let of = |i: usize| {
            all.windows(2)
                .map(|w| (w[1][i] - w[0][i]).powi(2))
                .sum::<f32>()
        };
        (0..count)
            .map(|i| (of(i) / (FRAMES - 1) as f32).sqrt())
            .collect()
    };
    let rms = |v: &[f32]| (v.iter().map(|v| v * v).sum::<f32>() / v.len() as f32).sqrt();
    let map = change(&errors);
    let mut sorted = map.clone();
    sorted.sort_by(|a, b| b.total_cmp(a));
    Judged {
        error: rms(&errors.concat()),
        flicker: rms(&map),
        worst: rms(&sorted[..count / 100]),
        far: rms(&change(&blurred)),
        map,
    }
}

/// How far single samples are off, from many tries with the same number of them everywhere.
fn know(
    name: &str,
    samples: u32,
    truth: &Take,
    device: RenderDevice,
) -> Result<Vec<Arc<Vec<f32>>>, String> {
    let count = truth.frames[0].len();
    let mut sums = vec![vec![0f32; count]; FRAMES];
    for seed in 0..TRIES {
        let take = film(name, samples, 100 + seed, device, REACH, |_| Spread::Even)?;
        for ((sums, a), b) in sums.iter_mut().zip(&take.frames).zip(&truth.frames) {
            for ((sum, a), b) in sums.iter_mut().zip(a).zip(b) {
                *sum += (shown(a) - shown(b)).powi(2);
            }
        }
    }
    let differ = |sum: f32| (sum / TRIES as f32 * samples as f32).sqrt();
    let one = |sums: Vec<f32>| Arc::new(sums.into_iter().map(differ).collect());
    Ok(sums.into_iter().map(one).collect())
}

fn png(values: impl Iterator<Item = [u8; 3]>) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, SIZE[0], SIZE[1]);
    encoder.set_color(png::ColorType::Rgb);
    let data: Vec<u8> = values.flatten().collect();
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&data).map_err(|e| e.to_string())?;
    drop(writer);
    Ok(bytes)
}

/// From black through red and yellow to white.
fn heat(part: f32) -> [u8; 3] {
    let p = part.clamp(0., 1.) * 3.;
    [p, p - 1., p - 2.].map(|v| (255. * v.clamp(0., 1.)) as u8)
}

fn link(bytes: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

fn write(file: &Path, values: impl Iterator<Item = f32>) -> Result<(), String> {
    let bytes: Vec<u8> = values.flat_map(f32::to_le_bytes).collect();
    std::fs::write(file, bytes).map_err(|e| e.to_string())
}

fn floats(file: &Path) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(file).map_err(|e| e.to_string())?;
    let (all, _) = bytes.as_chunks::<4>();
    Ok(all.iter().map(|v| f32::from_le_bytes(*v)).collect())
}

fn save(take: &Take, files: &Path) -> Result<(), String> {
    std::fs::create_dir_all(files).map_err(|e| e.to_string())?;
    for (i, (frame, shown)) in take.frames.iter().zip(&take.shown).enumerate() {
        let values = frame.iter().flatten().copied();
        write(&files.join(format!("{i}.raw")), values)?;
        std::fs::write(files.join(format!("{i}.png")), shown).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn load(files: &Path) -> Result<Take, String> {
    let mut take = Take::default();
    for i in 0..FRAMES {
        let values = floats(&files.join(format!("{i}.raw")))?;
        take.frames.push(values.as_chunks::<4>().0.to_vec());
        let shown = std::fs::read(files.join(format!("{i}.png"))).map_err(|e| e.to_string())?;
        take.shown.push(shown);
    }
    Ok(take)
}

/// Its name, how many frames to each side are cleaned with one, and how the samples of a
/// frame are spread.
type Way<'a> = (&'a str, usize, &'a dyn Fn(usize) -> Spread);

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = Path::new(args.first().ok_or("Name a folder for the results")?);
    let kept = args.iter().any(|a| a == "keep");
    let samples = args.iter().find_map(|a| a.parse().ok()).unwrap_or(16);
    let device = match args.iter().any(|a| a == "cpu") {
        true => RenderDevice::Cpu,
        false => RenderDevice::Gpu,
    };
    let chosen = |name: &str| {
        SCENES.iter().all(|(n, _)| !args.iter().any(|a| a == n)) || args.iter().any(|a| a == name)
    };
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let mut page = String::from(include_str!("sampling_study.html"));
    let mut results = Vec::new();
    let [width, height] = SIZE;
    let _ = write!(
        page,
        "<p>All ways get the time of {samples} even paths per pixel, in pictures of {width} × {height} pixels. The right pictures have {TRUTH}.</p>"
    );
    for (name, about) in SCENES.into_iter().filter(|(name, _)| chosen(name)) {
        eprintln!("{name}: the right pictures");
        let kept = |what: &str| kept.then(|| folder.join(format!("{name}-{what}")));
        let truth = match kept("right").filter(|f| f.is_dir()) {
            Some(files) => load(&files)?,
            None => film(name, TRUTH, 1, device, 0, |_| Spread::Even)?,
        };
        if let Some(files) = kept("right").filter(|f| !f.is_dir()) {
            save(&truth, &files)?;
        }
        eprintln!("{name}: what is best possible");
        let file = kept(&format!("known-{samples}"));
        let known = match file.as_ref().filter(|f| f.is_file()) {
            Some(file) => floats(file)?
                .chunks((width * height) as usize)
                .map(|frame| Arc::new(frame.to_vec()))
                .collect(),
            None => know(name, samples, &truth, device)?,
        };
        if let Some(file) = file.filter(|f| !f.is_file()) {
            let values = known.iter().flat_map(|frame| frame.iter().copied());
            write(&file, values)?;
        }
        let even = |_: usize| Spread::Even;
        let ways: [Way; 6] = [
            ("Each frame alone", 0, &even),
            ("Even", REACH, &even),
            ("By noise", REACH, &|_| Spread::Noise),
            ("By flicker", REACH, &|_| Spread::Flicker),
            ("Even, same time", REACH, &even),
            ("Best possible", REACH, &|frame| {
                Spread::Known(known[frame].clone())
            }),
        ];
        let _ = write!(page, "<h2>{name}</h2><p>{about}</p><div class=row>");
        let card = |page: &mut String, title: &str, frames: &[Vec<u8>], note: &str| {
            let list: Vec<String> = frames.iter().map(|f| format!("\"{}\"", link(f))).collect();
            let _ = write!(
                page,
                "<figure><figcaption>{title}</figcaption><canvas class=play data-frames='[{}]'></canvas><small>{note}</small></figure>",
                list.join(",")
            );
        };
        card(&mut page, "Right", &truth.shown, "");
        let mut maps = String::new();
        // Both ways take some time whatever the number of samples is.
        let tried = [
            (samples, Spread::Even),
            (3 * samples, Spread::Even),
            (samples, Spread::Noise),
            (samples, Spread::Flicker),
        ];
        let times = timed(name, device, &tried)?;
        let [plain, triple, noisy, clever] = [0, 1, 2, 3].map(|i| times[i]);
        let each = (triple - plain) / f64::from(2 * samples);
        let same = f64::from(samples) + (clever - plain) / each;
        // Other programs can make a mess of such short times.
        let most = f64::from(16 * samples);
        let same = if each > 0. {
            same.clamp(samples.into(), most)
        } else {
            samples.into()
        };
        for (title, reach, spread) in ways {
            // What an even picture could do in the time of the one before.
            let samples = match title == "Even, same time" {
                true => (same as u32).max(1),
                false => samples,
            };
            let seconds = match title {
                "Each frame alone" | "Even" => plain,
                "By noise" => noisy,
                _ => clever,
            };
            let take = film(name, samples, 1, device, reach, spread)?;
            let j = judge(&take, &truth);
            let paths = take.paths as f64 / (FRAMES as f64 * f64::from(width * height));
            eprintln!(
                "{name:6} {title:17} error {:5.2} flicker {:5.2} worst {:6.2} far {:5.2} paths {paths:5.1} {:5.2} s",
                j.error, j.flicker, j.worst, j.far, seconds
            );
            card(
                &mut page,
                title,
                &take.shown,
                &format!(
                    "flicker {:.2}, worst {:.1}, error {:.2}",
                    j.flicker, j.worst, j.error
                ),
            );
            let flicker = png(j.map.iter().map(|v| heat(v / 24.)))?;
            let most = (samples * 4) as f32;
            let spent = png(take.samples[FRAMES / 2]
                .iter()
                .map(|v| heat(*v as f32 / most)))?;
            let _ = write!(
                maps,
                "<figure><figcaption>{title}</figcaption><img src='{}'><small>flicker</small><img src='{}'><small>paths</small></figure>",
                link(&flicker),
                link(&spent)
            );
            results.push(serde_json::json!({
                "scene": name, "way": title, "error": j.error, "flicker": j.flicker,
                "worst_hundredth": j.worst, "from_afar": j.far, "paths_per_pixel": paths,
                "seconds_per_frame": seconds,
            }));
        }
        let _ = write!(
            page,
            "</div><details open><summary>Where it flickers and where the paths went</summary><p>Black is none. Flicker is white from 24 of 256 steps of a screen, and paths from 4 times the average.</p><div class=row>{maps}</div></details>"
        );
    }
    let _ = write!(
        page,
        "<h2>All numbers</h2><p>In steps of a screen that has 256 of them, averaged over all pixels. Smaller is better. Time is that of a picture four times as wide and high.</p><table><tr><th>Scene<th>Way<th>Flicker<th>Worst hundredth<th>From afar<th>Error<th>Paths per pixel<th>Seconds per frame</tr>"
    );
    for r in &results {
        let of = |key: &str| r[key].as_f64().unwrap_or_default();
        let _ = write!(
            page,
            "<tr><td>{}<td>{}<td>{:.2}<td>{:.1}<td>{:.2}<td>{:.2}<td>{:.1}<td>{:.2}</tr>",
            r["scene"].as_str().unwrap_or(""),
            r["way"].as_str().unwrap_or(""),
            of("flicker"),
            of("worst_hundredth"),
            of("from_afar"),
            of("error"),
            of("paths_per_pixel"),
            of("seconds_per_frame")
        );
    }
    page.push_str("</table>");
    std::fs::write(folder.join("index.html"), page).map_err(|e| e.to_string())?;
    let numbers = serde_json::to_vec_pretty(&results).map_err(|e| e.to_string())?;
    std::fs::write(folder.join("results.json"), numbers).map_err(|e| e.to_string())
}
