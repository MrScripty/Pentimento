//! Progressive rendering as a native caller, including reload on a separate renderer.
#![cfg(not(target_arch = "wasm32"))]
use pentimento_renderer::*;

const REVISION: &str = "triangle-test/v3";

fn scene() -> Renderer {
    let geometry = Scene {
        meshes: vec![Mesh {
            id: 8,
            positions: vec![[-0.92, -0.79, 0.], [0.75, -0.5, 0.], [0., 0.61, 0.]],
            indices: vec![0, 1, 2],
            ..Mesh::default()
        }],
        materials: vec![Material {
            base_color: [0.23, 0.6, 0.84, 1.],
            roughness: 0.35,
            ..Material::default()
        }],
        ..Scene::default()
    };
    let lighting = Lights {
        sources: vec![Light::Point {
            position: [0.9, -0.25, 1.3],
            color: [2.1, 0.7, 0.5],
            intensity: 50.,
            shadows: true,
        }],
        environment: [0.02, 0.03, 0.17],
    };
    Renderer::with_space(geometry, lighting, ColorSpace::AcesCg).unwrap()
}

fn camera() -> Job {
    Job {
        settings: RenderSettings {
            eye: [0., 0., 2.],
            target: [0.; 3],
            width: 17,
            height: 11,
            vertical_fov: 45.,
            samples: 9,
            seconds: 1.25,
            seed: 42,
            transparent: true,
            ..Job::default().settings
        },
        view: View {
            aperture: Some(2.8),
            focus: Some(2.2),
            ..View::default()
        },
        ..Job::default()
    }
}

fn compare(result: &Frame, reference: &Frame) {
    assert_eq!(result.report.paths, reference.report.paths);
    assert_eq!(result.report.size, reference.report.size);
    assert_eq!(result.report.output_space, reference.report.output_space);
    for (i, (a, b)) in result.pixels().zip(reference.pixels()).enumerate() {
        assert_eq!(a.map(f32::to_bits), b.map(f32::to_bits), "pixel {i}");
    }
    // Include every auxiliary pass, its variance and the EXR metadata.
    assert!(
        result.encode(OutputFormat::Exr).unwrap() == reference.encode(OutputFormat::Exr).unwrap()
    );
}

#[test]
fn split_runs_restore_exact_random_streams_across_thread_counts() {
    let job = camera();
    let mut renderer = scene();
    let mut reference_job = job.clone();
    reference_job.settings.samples = 3;
    let preview = renderer
        .render(&reference_job, |_, _| true)
        .unwrap()
        .unwrap();
    let reference = renderer.render(&job, |_, _| true).unwrap().unwrap();
    let pool = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
    };
    let saved = pool(1).install(|| {
        let mut task = renderer.progressive(&job, REVISION).unwrap();
        assert_eq!(task.progress().paths, 0);
        assert!(task.advance(1, |_| true).unwrap());
        assert!(task.advance(2, |_| true).unwrap());
        let bytes = task.checkpoint().unwrap();
        compare(&task.preview().unwrap(), &preview);
        assert_eq!(task.checkpoint().unwrap(), bytes);
        bytes
    });
    pool(3).install(|| {
        let mut second = scene();
        let mut task = second.resume(&job, REVISION, &saved).unwrap();
        assert_eq!(task.progress().samples, 3);
        assert_eq!(task.checkpoint().unwrap(), saved);
        task.advance(u32::MAX, |_| true).unwrap();
        assert!(task.progress().complete);
        let done = task.checkpoint().unwrap();
        let full = task.finish(|_, _| true).unwrap().unwrap();
        compare(&full, &reference);
        let mut one_call = second.progressive(&job, REVISION).unwrap();
        one_call.advance(job.settings.samples, |_| true).unwrap();
        assert_eq!(one_call.checkpoint().unwrap(), done);
    });
}

#[test]
fn adaptive_sampling_and_both_filters_preserve_exact_multichannel_exr() {
    for (native, legacy) in [(false, false), (false, true), (true, true)] {
        let mut job = camera();
        job.settings.samples = 97;
        job.noise_threshold = Some(0.025);
        job.passes = true;
        job.denoise = native;
        job.settings.denoise = legacy;
        let mut renderer = scene();
        let reference = renderer.render(&job, |_, _| true).unwrap().unwrap();
        let count = u64::from(job.settings.width * job.settings.height);
        assert!(reference.report.paths > count * 64 && reference.report.paths < count * 97);
        let bytes = {
            let mut task = renderer.progressive(&job, REVISION).unwrap();
            task.advance(70, |_| true).unwrap();
            task.checkpoint().unwrap()
        };
        let mut task = renderer.resume(&job, REVISION, &bytes).unwrap();
        task.advance(40, |_| true).unwrap();
        assert!(task.progress().complete);
        assert_eq!(task.progress().paths, reference.report.paths);
        let final_checkpoint = task.checkpoint().unwrap();
        assert!(task.finish(|_, _| false).unwrap().is_none());
        let restored = renderer.resume(&job, REVISION, &final_checkpoint).unwrap();
        assert!(restored.progress().complete);
        compare(&restored.finish(|_, _| true).unwrap().unwrap(), &reference);
    }
}

#[test]
fn interruption_within_a_bounce_or_sweep_never_commits_incomplete_paths() {
    let mut job = camera();
    job.settings.width = 129;
    job.settings.height = 67;
    job.settings.samples = 2;
    job.settings.transparent = false;
    let mut renderer = scene();
    let reference = renderer.render(&job, |_, _| true).unwrap().unwrap();
    let mut task = renderer.progressive(&job, REVISION).unwrap();
    let empty = task.checkpoint().unwrap();
    let mut calls = 0;
    assert!(
        !task
            .advance(1, |_| {
                calls += 1;
                calls == 1
            })
            .unwrap()
    );
    assert_eq!(task.progress().paths, 0);
    assert_eq!(task.checkpoint().unwrap(), empty);
    assert!(!task.advance(2, |p| p.next_pixel == 0).unwrap());
    let cursor = task.progress();
    assert_eq!(cursor.samples, 0);
    assert!(cursor.next_pixel > 0 && cursor.next_pixel < (129 * 67));
    assert_eq!(cursor.paths, cursor.next_pixel as u64);
    let preview = task.preview().unwrap();
    assert!(preview.pixels().take(cursor.next_pixel).all(|p| p[3] == 1.));
    assert!(
        preview
            .pixels()
            .skip(cursor.next_pixel)
            .all(|p| p == [0.; 4])
    );
    let bytes = task.checkpoint().unwrap();
    drop(task);
    let mut task = renderer.resume(&job, REVISION, &bytes).unwrap();
    assert_eq!(task.progress(), cursor);
    task.advance(1, |_| true).unwrap();
    assert_eq!(task.progress().paths, 129 * 67);
    assert_eq!(task.progress().samples, 1);
    task.advance(1, |_| true).unwrap();
    compare(&task.finish(|_, _| true).unwrap().unwrap(), &reference);
}

#[test]
fn constant_scene_finishes_early_and_bad_checkpoints_are_rejected() {
    let mut job = camera();
    job.settings.eye = [0., 0., -2.];
    job.settings.target = [0., 0., -3.];
    job.settings.samples = 128;
    job.noise_threshold = Some(0.01);
    let mut renderer = scene();
    let mut task = renderer.progressive(&job, REVISION).unwrap();
    task.advance(128, |_| true).unwrap();
    assert!(task.progress().complete);
    assert_eq!(task.progress().samples, 64);
    let mut bytes = task.checkpoint().unwrap();
    drop(task);
    assert!(renderer.resume(&job, "triangle-test/v4", &bytes).is_err());
    assert!(
        renderer
            .resume(&job, REVISION, &bytes[..bytes.len() - 1])
            .is_err()
    );
    assert!(renderer.resume(&job, REVISION, &[]).is_err());
    let mut changed = job.clone();
    changed.settings.seed += 1;
    assert!(renderer.resume(&changed, REVISION, &bytes).is_err());
    let i = bytes.len() - 10;
    bytes[i] ^= 1;
    assert!(renderer.resume(&job, REVISION, &bytes).is_err());
    assert!(renderer.progressive(&job, "").is_err());
    assert!(
        renderer
            .progressive(&job, REVISION)
            .unwrap()
            .finish(|_, _| true)
            .is_err()
    );
    job.device = RenderDevice::Gpu;
    assert!(renderer.progressive(&job, REVISION).is_err());
}

#[test]
fn halton_resume_preserves_every_sample_and_rejects_adaptive_thresholds() {
    let mut job = camera();
    let mut renderer = scene();
    let independent = renderer.render(&job, |_, _| true).unwrap().unwrap();
    job.view.sampler = Sampler::Halton;
    let reference = renderer.render(&job, |_, _| true).unwrap().unwrap();
    assert!(independent.pixels().ne(reference.pixels()));
    let mut partial = renderer.progressive(&job, REVISION).unwrap();
    partial.advance(3, |_| true).unwrap();
    let saved = partial.checkpoint().unwrap();
    drop(partial);
    assert!(renderer.resume(&camera(), REVISION, &saved).is_err());
    let mut resumed = renderer.resume(&job, REVISION, &saved).unwrap();
    resumed.advance(u32::MAX, |_| true).unwrap();
    compare(&resumed.finish(|_, _| true).unwrap().unwrap(), &reference);
    job.noise_threshold = Some(0.1);
    assert!(renderer.render(&job, |_, _| true).is_err());
    assert!(renderer.progressive(&job, REVISION).is_err());
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires a hardware adapter"]
fn halton_cpu_hybrid_match_on_a_glossy_surface() {
    let mut job = camera();
    job.view.sampler = Sampler::Halton;
    let mut renderer = scene();
    let cpu = renderer.render(&job, |_, _| true).unwrap().unwrap();
    job.device = RenderDevice::Gpu;
    let gpu = renderer.render(&job, |_, _| true).unwrap().unwrap();
    for (a, b) in cpu.pixels().zip(gpu.pixels()) {
        for (x, y) in a.into_iter().zip(b) {
            assert!((x - y).abs() < 0.0001, "{a:?} {b:?}");
        }
    }
    assert!(renderer.render_ggx_gpu(&job, |_, _| true).is_err());
}

fn part(job: &Job, size: [u32; 2], at: [u32; 2]) -> Job {
    let mut part = job.clone();
    part.view.crop = Some(Crop {
        frame: [job.settings.width, job.settings.height],
        at,
    });
    [part.settings.width, part.settings.height] = size;
    part
}

#[test]
fn a_region_holds_the_pixels_of_the_whole_frame() {
    let mut whole = camera();
    whole.settings.samples = 3;
    let mut renderer = scene();
    let frame = renderer.render(&whole, |_, _| true).unwrap().unwrap();
    let pixels: Vec<_> = frame.pixels().collect();
    let region = part(&whole, [7, 5], [6, 4]);
    let found = renderer.render(&region, |_, _| true).unwrap().unwrap();
    assert_eq!(found.report.size, [7, 5]);
    for (i, pixel) in found.pixels().enumerate() {
        assert_eq!(pixel, pixels[(i / 7 + 4) * 17 + i % 7 + 6], "pixel {i}");
    }
    for (size, at) in [([12, 5], [6, 4]), ([1, 1], [u32::MAX, 0]), ([7, 8], [0, 4])] {
        let error = renderer.render(&part(&whole, size, at), |_, _| true);
        assert!(error.err().unwrap().contains("beyond the frame"));
    }
}

#[test]
fn filtered_previews_end_as_the_finished_picture_and_change_nothing() {
    let mut job = camera();
    job.settings.denoise = true;
    let mut renderer = scene();
    let mut task = renderer.progressive(&job, REVISION).unwrap();
    // Before the first path there is nothing to filter.
    assert!(
        task.cleaned_preview()
            .unwrap()
            .pixels()
            .all(|p| p == [0.; 4])
    );
    task.advance(4, |_| true).unwrap();
    let before = task.checkpoint().unwrap();
    let raw: Vec<_> = task.preview().unwrap().pixels().collect();
    let clean: Vec<_> = task.cleaned_preview().unwrap().pixels().collect();
    assert_ne!(raw, clean);
    assert_eq!(task.checkpoint().unwrap(), before);
    task.advance(u32::MAX, |_| true).unwrap();
    let last = task.cleaned_preview().unwrap();
    compare(&last, &task.finish(|_, _| true).unwrap().unwrap());
    assert_eq!(last.rgba8().unwrap().len(), 17 * 11 * 4);
}

#[test]
fn other_lights_need_no_new_scene() {
    let job = camera();
    let mut renderer = scene();
    let before = renderer.render(&job, |_, _| true).unwrap().unwrap();
    let night = || Lights {
        environment: [0.3, 0.1, 0.],
        ..Default::default()
    };
    renderer.set_lights(night()).unwrap();
    let changed = renderer.render(&job, |_, _| true).unwrap().unwrap();
    assert!(before.pixels().ne(changed.pixels()));
    assert!(changed.pixels().any(|p| p[0] > p[2] + 0.01));
    let mut wrong = night();
    wrong.environment[0] = f32::NAN;
    assert!(renderer.set_lights(wrong).is_err());
    compare(
        &renderer.render(&job, |_, _| true).unwrap().unwrap(),
        &changed,
    );
}

#[test]
fn passes_are_seen_while_the_picture_grows() {
    let mut job = camera();
    job.passes = true;
    let mut renderer = scene();
    let pass = |run: &Progressive, pass| run.pass_rgba8(pass).unwrap();
    let mut run = renderer.progressive(&job, REVISION).unwrap();
    assert!(pass(&run, Pass::Albedo).iter().all(|v| *v == 0));
    while !run.progress().complete {
        run.advance(4, |_| true).unwrap();
    }
    let growing = Pass::ALL.map(|of| pass(&run, of));
    drop(run);
    let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
    for (of, seen) in Pass::ALL.into_iter().zip(&growing) {
        let whole = frame.pass_rgba8(of).unwrap();
        let near = seen.iter().zip(&whole).all(|(a, b)| a.abs_diff(*b) <= 1);
        assert!(near, "{of:?}");
    }
    // The middle of the triangle faces the camera and has the color of its material.
    let middle = 4 * (5 * 17 + 8);
    let color = [0.23_f32, 0.6, 0.84].map(|v| 255. * (1.055 * v.powf(1. / 2.4) - 0.055));
    for (seen, expected) in growing[0][middle..].iter().zip(color) {
        assert!(
            (f32::from(*seen) - expected).abs() < 1.5,
            "{seen} {expected}"
        );
    }
    assert_eq!(growing[1][middle..middle + 4], [128, 128, 255, 255]);
    assert_eq!(growing[0][..4], [0, 0, 0, 255], "nothing is there");
    job.passes = false;
    let frame = renderer.render(&job, |_, _| true).unwrap().unwrap();
    assert!(frame.pass_rgba8(Pass::Depth).is_err());
}
