//! Trace a saved project on the graphics card, print how long each part takes, and compare
//! the picture with one of the processor.
//!
//! `trace_speed project.pentimento [WIDTHxHEIGHT] [SAMPLES] [SAMPLES OF THE CPU]`
//!
//! Without samples for the processor there is no comparison. The pictures agree if their
//! difference is about as large as their noise.
use pentimento_scene::{RenderDevice, RenderOptions};
use std::time::Instant;

/// Mean color of blocks of 8 by 8 pixels, which have less noise.
fn blocks(pixels: &[[f32; 4]], width: usize) -> Vec<[f64; 3]> {
    let (across, down) = (width / 8, pixels.len() / width / 8);
    let mut out = vec![[0f64; 3]; across * down];
    for (i, p) in pixels.iter().enumerate() {
        let (x, y) = (i % width / 8, i / width / 8);
        if x < across && y < down {
            for c in 0..3 {
                out[y * across + x][c] += f64::from(p[c]) / 64.;
            }
        }
    }
    out
}

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let project = args.first().ok_or("Name a project")?;
    let count = |i: usize, other: u32| -> Result<u32, String> {
        args.get(i).map_or(Ok(other), |v| {
            v.parse().map_err(|e| format!("Samples {v}: {e}"))
        })
    };
    let size = match args.get(1) {
        Some(size) => {
            let (w, h) = size.split_once('x').ok_or("The size is WIDTHxHEIGHT")?;
            let edge = |v: &str| v.parse::<u32>().map_err(|e| format!("Size {v}: {e}"));
            Some([edge(w)?, edge(h)?])
        }
        None => None,
    };
    let samples = count(2, 64)?;
    let reference = count(3, 0)?;
    let options = RenderOptions {
        device: RenderDevice::Gpu,
        size,
        samples: Some(samples),
        ..Default::default()
    };
    let mut since = Instant::now();
    let mut lap = |what: &str| {
        let spent = since.elapsed().as_secs_f64();
        println!("{what}: {spent:.2} s");
        since = Instant::now();
        spent
    };
    let (mut renderer, mut job) = options.prepare_file(std::path::Path::new(project))?;
    job.settings.denoise = false;
    lap("Open and prepare the project");
    let mut picture = renderer.gpu_progressive(&job)?;
    println!("{}", picture.device());
    lap("Copy the scene to the graphics card");
    while picture.step()?.samples == 0 {}
    lap("First sample");
    while !picture.step()?.complete {}
    let spent = lap("Other samples");
    let [w, h] = [job.settings.width, job.settings.height];
    let paths = f64::from(w) * f64::from(h) * f64::from(samples - 1);
    println!("{:.2} million paths a second", paths / spent / 1e6);
    let fast = picture.preview()?;
    lap("Read the picture back");
    let cleaned = pentimento_renderer::Job {
        settings: pentimento_renderer::RenderSettings {
            denoise: true,
            samples: 4,
            ..job.settings.clone()
        },
        ..job.clone()
    };
    let mut again = renderer.gpu_progressive(&cleaned)?;
    while !again.step()?.complete {}
    lap("Another picture of 4 samples");
    let shown = again.cleaned_preview()?;
    lap("Reduce its noise");
    shown.rgba8()?;
    lap("Prepare it for the screen");
    if reference == 0 {
        return Ok(());
    }

    job.device = RenderDevice::Cpu;
    job.settings.samples = reference;
    let slow = renderer
        .render(&job, |_, _| true)?
        .ok_or("The picture was given up")?;
    let spent = lap("The same on the processor");
    let paths = f64::from(w) * f64::from(h) * f64::from(reference);
    println!("{:.3} million paths a second", paths / spent / 1e6);
    // Another seed shows how far two pictures of the processor are apart.
    job.settings.seed = job.settings.seed.wrapping_add(1);
    let other = renderer
        .render(&job, |_, _| true)?
        .ok_or("The picture was given up")?;
    let [fast, slow, other] = [&fast, &slow, &other].map(|frame| {
        let pixels: Vec<_> = frame.pixels().collect();
        blocks(&pixels, w as usize)
    });
    let mean = |v: &[[f64; 3]]| {
        let sum: f64 = v.iter().flatten().sum();
        sum / (3 * v.len()) as f64
    };
    let apart = |a: &[[f64; 3]], b: &[[f64; 3]]| {
        let sum: f64 = a
            .iter()
            .zip(b)
            .flat_map(|(a, b)| (0..3).map(|c| (a[c] - b[c]).powi(2)))
            .sum();
        (sum / (3 * a.len()) as f64).sqrt()
    };
    println!(
        "Mean light {:.5} on the graphics card, {:.5} and {:.5} on the processor",
        mean(&fast),
        mean(&slow),
        mean(&other)
    );
    println!(
        "Blocks differ by {:.5}, two pictures of the processor by {:.5}",
        apart(&fast, &slow),
        apart(&other, &slow)
    );
    Ok(())
}
