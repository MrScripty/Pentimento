//! Both tracers must agree within their noise. Their random numbers differ, so the tests
//! compare means with the errors that the samples themselves tell.
use super::*;

const SIZE: u32 = 40;

fn sphere(id: u64, center: [f32; 3], radius: f32, material: usize) -> Mesh {
    let (rows, columns) = (24, 48);
    let mut mesh = Mesh {
        id,
        material,
        ..Default::default()
    };
    for i in 0..=rows {
        for j in 0..=columns {
            let (v, u) = (i as f32 / rows as f32, j as f32 / columns as f32);
            let ((s, c), (sn, cs)) = ((v * PI).sin_cos(), (u * TAU).sin_cos());
            let n = Vec3::new(s * cs, c, -s * sn);
            mesh.positions
                .push((Vec3::from(center) + n * radius).to_array());
            mesh.normals.push(n.to_array());
            mesh.uvs.push([u, v]);
            if i < rows && j < columns {
                let a = i * (columns + 1) + j;
                let b = a + columns + 1;
                mesh.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
            }
        }
    }
    mesh
}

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

fn floor(id: u64, material: usize) -> Mesh {
    let (a, y) = (3., -0.6);
    quad(
        id,
        [[-a, y, a], [a, y, a], [a, y, -a], [-a, y, -a]],
        material,
    )
}

/// Balls in a row on a floor, one for each material after the first.
fn row(materials: Vec<Material>) -> Scene {
    let count = materials.len() - 1;
    let mut meshes = vec![floor(1, 0)];
    for i in 0..count {
        let x = (i as f32 - 0.5 * (count as f32 - 1.)) * 0.75;
        meshes.push(sphere(2 + i as u64, [x, -0.25, 0.], 0.35, 1 + i));
    }
    Scene {
        meshes,
        materials,
        ..Default::default()
    }
}

fn job(device: RenderDevice, samples: u32) -> Job {
    Job {
        settings: RenderSettings {
            width: SIZE,
            height: SIZE,
            eye: [0.4, 0.7, 3.],
            target: [0., -0.2, 0.],
            samples,
            bounces: 5,
            denoise: false,
            ..Default::default()
        },
        device,
        passes: true,
        ..Default::default()
    }
}

fn gpu(renderer: &mut Renderer, job: &Job) -> Frame {
    let mut run = renderer.gpu_progressive(job).unwrap();
    while !run.step().unwrap().complete {}
    run.finish(|_, _| true).unwrap().unwrap()
}

/// Bright rare paths would make the errors themselves unreliable, so compare blocks.
fn agree(label: &str, a: &Frame, b: &Frame) {
    let [wide, high] = a.report.size.map(|v| v as usize);
    let (pixels, others): (Vec<_>, Vec<_>) = (a.pixels().collect(), b.pixels().collect());
    let (first, second) = (a.passes.as_ref().unwrap(), b.passes.as_ref().unwrap());
    let edge = 5;
    let (mut squares, mut count) = (0f64, 0.);
    let (mut all, mut errors, mut light) = (0f64, 0f64, 0f64);
    for by in 0..high / edge {
        for bx in 0..wide / edge {
            for channel in 0..3 {
                let (mut difference, mut variance) = (0f64, 0f64);
                for i in 0..edge * edge {
                    let at = (by * edge + i / edge) * wide + bx * edge + i % edge;
                    difference += f64::from(pixels[at][channel] - others[at][channel]);
                    light += f64::from(others[at][channel]);
                    for p in [&first[at], &second[at]] {
                        variance += f64::from(p.variance[channel]) / f64::from(p.samples);
                    }
                }
                all += difference;
                errors += variance;
                // Rounding of thousands of equal samples is no difference.
                let part = difference.powi(2) / (variance + 1e-7);
                if part > 20. {
                    let errors = part.sqrt();
                    eprintln!("  block {bx} {by} {channel}: {difference:.5}, {errors:.1} errors");
                }
                squares += part;
                count += 1.;
            }
        }
    }
    let (spread, bias) = (squares / count, all / (errors + 1e-7).sqrt());
    eprintln!(
        "{label}: spread {spread:.2}, bias {bias:.2} errors or {:.3} %",
        100. * all / light
    );
    // Samples of neighboring pixels are related, so the real errors of a whole picture are
    // almost twice these. Over 12 seeds of 1024 samples the lamps differed by 0.004 %.
    let same = bias.abs() < 4. || (all / light).abs() < 0.002;
    assert!(light > 0. && spread < 1.7 && same, "{label}");
}

fn compare(label: &str, scene: Scene, lights: impl Lighting + 'static, change: impl Fn(&mut Job)) {
    let mut renderer = Renderer::with_space(scene, lights, ColorSpace::AcesCg).unwrap();
    let mut cpu_job = job(RenderDevice::Cpu, 512);
    let mut gpu_job = job(RenderDevice::Gpu, 2048);
    change(&mut cpu_job);
    change(&mut gpu_job);
    let slow = renderer.render(&cpu_job, |_, _| true).unwrap().unwrap();
    let fast = gpu(&mut renderer, &gpu_job);
    agree(label, &fast, &slow);
}

fn day() -> Lights {
    Lights {
        environment: [0.5, 0.6, 0.8],
        sources: vec![
            Light::Directional {
                direction: [0.5, 1., 0.6],
                color: [1., 0.9, 0.7],
                intensity: 1.5,
                shadows: true,
            },
            Light::Point {
                position: [-1.2, 0.8, 1.],
                color: [1., 0.4, 0.2],
                intensity: 12.,
                shadows: true,
            },
        ],
    }
}

fn lamps() -> Lights {
    Lights {
        environment: [0.02; 3],
        sources: vec![
            Light::Rectangle {
                center: [0., 1.6, 0.4],
                axis_u: [0.8, 0., 0.],
                axis_v: [0.1, 0.1, 0.6],
                color: [1., 0.8, 0.6],
                intensity: 6.,
                shadows: true,
            },
            Light::Disk {
                center: [-1.5, 0.3, 0.8],
                axis_u: [0., 0.5, 0.],
                axis_v: [0.2, 0., 0.4],
                color: [0.3, 0.6, 1.],
                intensity: 8.,
                shadows: true,
            },
            Light::Spot {
                position: [1.2, 1.2, 1.4],
                direction: [-0.8, -1.2, -1.2],
                inner_angle: 0.2,
                outer_angle: 0.6,
                color: [0.4, 1., 0.5],
                intensity: 4.,
                shadows: true,
            },
        ],
    }
}

fn plain(color: [f32; 3]) -> Material {
    let [r, g, b] = color;
    Material {
        base_color: [r, g, b, 1.],
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn coats_metal_and_velvet_agree_under_the_sky_and_lamps() {
    let materials = || {
        vec![
            plain([0.6, 0.5, 0.4]),
            Material {
                roughness: 0.15,
                metallic: 1.,
                ..plain([0.9, 0.6, 0.2])
            },
            Material {
                roughness: 0.6,
                coat: 0.9,
                coat_roughness: 0.05,
                ..plain([0.7, 0.05, 0.04])
            },
            Material {
                roughness: 0.9,
                sheen: 1.,
                metallic: 0.3,
                ..plain([0.1, 0.15, 0.4])
            },
        ]
    };
    compare("surfaces in daylight", row(materials()), day(), |_| {});
    compare("surfaces and lamps", row(materials()), lamps(), |_| {});
    compare("the last bounce", row(materials()), day(), |job| {
        job.settings.bounces = 0;
    });
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn glass_agrees_smooth_rough_and_nested() {
    let glass = |roughness, ior| Material {
        transmission: 1.,
        roughness,
        ior,
        ..plain([0.8, 0.95, 0.9])
    };
    let mut scene = row(vec![
        plain([0.6, 0.5, 0.4]),
        glass(0.02, 1.5),
        glass(0.5, 1.33),
        Material {
            transmission: 0.5,
            ..glass(0.2, 1.7)
        },
    ]);
    // Another ball within the first.
    scene.meshes.push(sphere(9, [-0.75, -0.25, 0.], 0.2, 2));
    compare("glass in daylight", scene.clone(), day(), |job| {
        job.settings.bounces = 8;
    });
    compare("glass and lamps", scene, lamps(), |_| {});
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn brushed_metal_films_and_rainbows_agree() {
    let mut scene = row(vec![
        plain([0.6, 0.5, 0.4]),
        Material {
            metallic: 1.,
            roughness: 0.25,
            anisotropy: 0.8,
            anisotropy_rotation: 0.6,
            ..plain([0.9, 0.7, 0.5])
        },
        Material {
            roughness: 0.3,
            film_thickness: 420.,
            film_ior: 1.35,
            coat: 0.4,
            ..plain([0.05, 0.05, 0.08])
        },
        Material {
            transmission: 1.,
            roughness: 0.05,
            ior: 1.7,
            dispersion: 1.,
            film_thickness: 250.,
            ..plain([0.9; 3])
        },
    ]);
    compare("grain along the texture", scene.clone(), day(), |job| {
        job.settings.bounces = 6;
    });
    for mesh in &mut scene.meshes {
        mesh.uvs.clear();
    }
    scene.materials[3].metallic = 0.5;
    compare("grain of its own", scene, lamps(), |_| {});
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn skin_and_leaves_agree() {
    let body = Body {
        scatter: 0.9,
        reach: [0.2, 0.08, 0.04],
        glow: 0.6,
        ..Default::default()
    };
    let leaf = Body {
        through: 0.6,
        far_color: [0.4, 0.8, 0.1],
        ..Default::default()
    };
    let mut scene = row(vec![
        plain([0.6, 0.5, 0.4]),
        Material {
            body,
            ..plain([0.8, 0.5, 0.4])
        },
        Material {
            body: leaf,
            ..plain([0.2, 0.6, 0.1])
        },
    ]);
    let sheet = [
        [-0.3, 0.2, 0.5],
        [0.3, 0.2, 0.5],
        [0.3, 0.8, 0.3],
        [-0.3, 0.8, 0.3],
    ];
    scene.meshes.push(quad(7, sheet, 2));
    compare("skin in daylight", scene.clone(), day(), |_| {});
    compare("skin and lamps", scene, lamps(), |_| {});
}

fn texture(size: u32, repeats: bool, srgb: bool, at: impl Fn(u32, u32) -> [u8; 4]) -> Texture {
    let texels = (0..size * size).flat_map(|i| at(i % size, i / size));
    Texture {
        width: size,
        height: size,
        rgba: texels.collect(),
        srgb,
        repeats,
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn textures_cutouts_and_glowing_objects_agree() {
    let mut scene = row(vec![
        Material {
            base_texture: Some(0),
            surface_texture: Some(1),
            uv_transform: glam::Affine2::from_scale(Vec2::splat(3.)),
            ..plain([1.; 3])
        },
        Material {
            base_texture: Some(2),
            normal_texture: Some(3),
            occlusion_texture: Some(1),
            finish_texture: Some(4),
            ..plain([0.9; 3])
        },
        Material {
            base_texture: Some(0),
            alpha_mode: AlphaMode::Blend,
            ..plain([0.9, 0.9, 1.])
        },
        Material {
            emission: [3., 1.5, 0.5],
            emission_texture: Some(0),
            alpha_mode: AlphaMode::Mask(0.5),
            base_texture: Some(0),
            ..plain([0.3; 3])
        },
    ]);
    let check = |x: u32, y: u32| (x / 2 + y / 2).is_multiple_of(2);
    scene.textures = vec![
        texture(8, true, true, |x, y| {
            if check(x, y) {
                [220, 180, 90, 255]
            } else {
                [40, 90, 160, 100]
            }
        }),
        texture(8, false, false, |x, y| {
            [200, (x * 30) as u8, (y * 30) as u8, 255]
        }),
        Texture {
            width: 2,
            height: 2,
            acescg: vec![
                [0.6, 0.1, 0.1, 1.],
                [0.1, 0.6, 0.1, 1.],
                [0.1, 0.1, 0.6, 1.],
                [0.5; 4],
            ],
            ..Default::default()
        },
        texture(16, true, false, |x, y| {
            [128 + (x * 5) as u8, 128 - (y * 5) as u8, 230, 255]
        }),
        texture(4, false, false, |x, y| {
            [(x * 80) as u8, (y * 60) as u8, 20, 90]
        }),
    ];
    let count = scene.meshes[2].positions.len();
    scene.meshes[2].colors = (0..count)
        .map(|i| [1., i as f32 / count as f32, 0.5, 0.9])
        .collect();
    compare("textures in daylight", scene.clone(), day(), |_| {});
    let dark = Lights {
        environment: [0.; 3],
        sources: vec![],
    };
    compare("only glowing objects", scene.clone(), dark.clone(), |_| {});
    compare("glow at the last bounce", scene, dark, |job| {
        job.settings.bounces = 0;
    });
}

/// A closed body between two corners, for fog.
fn body(id: u64, low: [f32; 3], high: [f32; 3]) -> Mesh {
    let corner = |i: usize| [0, 1, 2].map(|a| if i >> a & 1 == 0 { low[a] } else { high[a] });
    Mesh {
        id,
        positions: (0..8).map(corner).collect(),
        indices: vec![
            0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4,
            6, 1, 3, 5, 3, 7, 5,
        ],
        ..Default::default()
    }
}

/// The filter of the card does the same as that of the host.
fn cleaned_alike(run: &GpuProgressive, shown: &Frame) {
    let slow = run.cleaned_by_host().unwrap();
    for (a, b) in shown.pixels().zip(slow.pixels()) {
        let same = |(a, b): (f32, f32)| (a - b).abs() < 2e-3 * b.abs().max(0.05);
        assert!(a.into_iter().zip(b).all(same), "{a:?} {b:?}");
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn fog_is_cleaned_alike_on_both() {
    let mut scene = row(vec![plain([0.6, 0.5, 0.4]), plain([0.2, 0.4, 0.8])]);
    scene.meshes.push(Mesh {
        material: scene.materials.len(),
        ..body(8, [-1.5, -0.55, -0.6], [0.3, 0.7, 0.6])
    });
    scene.materials.push(Material {
        fog: Some(Fog {
            scattering: [2., 3., 4.],
            absorption: [0.2; 3],
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut renderer = Renderer::with_space(scene, day(), ColorSpace::AcesCg).unwrap();
    let mut wide = job(RenderDevice::Gpu, 6);
    (wide.settings.width, wide.settings.height) = (160, 90);
    wide.settings.denoise = true;
    let mut run = renderer.gpu_progressive(&wide).unwrap();
    while !run.progress().complete {
        run.step().unwrap();
        cleaned_alike(&run, &run.cleaned_preview().unwrap());
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn a_picture_grows_in_steps_and_shows_every_pass() {
    let scene = || row(vec![plain([0.6, 0.5, 0.4]), plain([0.2, 0.4, 0.8])]);
    let mut renderer = Renderer::with_space(scene(), day(), ColorSpace::AcesCg).unwrap();
    let mut wide = job(RenderDevice::Gpu, 9);
    (wide.settings.width, wide.settings.height) = (203, 117);
    wide.settings.denoise = true;
    wide.view.aperture = Some(2.8);
    let mut run = renderer.gpu_progressive(&wide).unwrap();
    assert!(run.preview().unwrap().pixels().all(|p| p == [0.; 4]));
    let mut last = run.progress();
    while !last.complete {
        let next = run.step().unwrap();
        assert!(next.paths > last.paths);
        last = next;
        let shown = run.cleaned_preview().unwrap();
        cleaned_alike(&run, &shown);
        let traced = last.samples as usize * 203 * 117 + last.next_pixel;
        // The rows of an unfinished sweep may have several samples already.
        assert!(last.paths >= traced as u64);
        assert!(shown.pixels().take(traced).all(|p| p[3] > 0.99));
        for pass in Pass::ALL {
            assert_eq!(run.pass_rgba8(pass).unwrap().len(), 203 * 117 * 4);
        }
    }
    assert_eq!(last.paths, 9 * 203 * 117);
    let whole = run.preview().unwrap();
    let done = run.finish(|_, _| true).unwrap().unwrap();
    assert!(
        done.pixels().zip(whole.pixels()).any(|(a, b)| a != b),
        "filtered"
    );
    // A part of the frame has the same samples as the whole of it.
    let mut part = wide.clone();
    (part.settings.width, part.settings.height) = (40, 30);
    part.settings.denoise = false;
    part.view.crop = Some(Crop {
        frame: [203, 117],
        at: [70, 50],
    });
    let part = gpu(&mut renderer, &part);
    let whole: Vec<_> = whole.pixels().collect();
    for (i, pixel) in part.pixels().enumerate() {
        let other = whole[(50 + i / 40) * 203 + 70 + i % 40];
        assert!(pixel.iter().zip(other).all(|(a, b)| (a - b).abs() < 1e-4));
    }
    // Other lights need no new scene.
    renderer.set_lights(lamps()).unwrap();
    let mut slow = job(RenderDevice::Cpu, 256);
    slow.settings.transparent = true;
    let fast = Job {
        device: RenderDevice::Gpu,
        ..slow.clone()
    };
    let fast = gpu(&mut renderer, &fast);
    let slow = renderer.render(&slow, |_, _| true).unwrap().unwrap();
    agree("after a change of the lights", &fast, &slow);
}

/// Compare with graphs on some of the objects.
fn compare_graphs(
    label: &str,
    scene: Scene,
    lights: impl Lighting + 'static,
    graphs: &[(u64, &str)],
) {
    let dots = image::ImageBuffer::from_fn(16, 16, |x, y| {
        let on = (x / 4 + y / 4) % 2 == 0;
        image::Rgba(if on {
            [230u8, 120, 40, 255]
        } else {
            [30u8, 90, 160, 0]
        })
    });
    let dots = crate::MaterialImage::inline(
        std::sync::Arc::new(image::DynamicImage::from(dots)),
        true,
        false,
    );
    let pictures = [("dots".to_owned(), dots)].into();
    let graphs = graphs.iter().map(|&(object, nodes)| {
        let text = format!(r#"<materialx version="1.39">{nodes}</materialx>"#);
        let graph = crate::MaterialX::with_managed_images(&text, None, &pictures);
        (
            object,
            graph.unwrap_or_else(|e| panic!("{label}, {object}: {e}")),
        )
    });
    let mut renderer = Renderer::with_space(scene, lights, ColorSpace::AcesCg).unwrap();
    renderer.set_materials(graphs.collect()).unwrap();
    let started = std::time::Instant::now();
    let slow = renderer.render(&job(RenderDevice::Cpu, 512), |_, _| true);
    let there = started.elapsed();
    let fast = gpu(&mut renderer, &job(RenderDevice::Gpu, 2048));
    eprintln!(
        "{label}: {there:.1?} here, {:.1?} there",
        started.elapsed() - there
    );
    agree(label, &fast, &slow.unwrap().unwrap());
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn graphs_agree_in_pictures() {
    const TILES: &str = r#"
        <checkerboard name="tiles" type="color3"><input name="uvtiling" type="vector2" value="6,6"/>
          <input name="color1" type="color3" value="0.7,0.6,0.5"/>
          <input name="color2" type="color3" value="0.2,0.3,0.35"/></checkerboard>
        <position name="p" type="vector3"/>
        <multiply name="q" type="vector3"><input name="in1" type="vector3" nodename="p"/>
          <input name="in2" type="float" value="5"/></multiply>
        <fractal3d name="n" type="float"><input name="position" type="vector3" nodename="q"/>
          <input name="amplitude" type="float" value="0.3"/></fractal3d>
        <add name="rough" type="float"><input name="in1" type="float" nodename="n"/>
          <input name="in2" type="float" value="0.5"/></add>
        <bump name="relief" type="vector3"><input name="height" type="float" nodename="n"/>
          <input name="scale" type="float" value="0.4"/></bump>
        <standard_surface name="s" type="surfaceshader">
          <input name="base_color" type="color3" nodename="tiles"/>
          <input name="specular_roughness" type="float" nodename="rough"/>
          <input name="normal" type="vector3" nodename="relief"/></standard_surface>"#;
    const DISNEY: &str = r#"
        <disney_principled name="s" type="surfaceshader">
          <input name="baseColor" type="color3" value="0.7,0.2,0.1"/>
          <input name="roughness" type="float" value="0.7"/>
          <input name="metallic" type="float" value="0.2"/>
          <input name="clearcoat" type="float" value="0.6"/>
          <input name="clearcoatGloss" type="float" value="0.8"/></disney_principled>"#;
    const CLAY: &str = r#"
        <image name="dots" type="color3"><input name="file" type="filename" value="dots"/></image>
        <oren_nayar_diffuse_bsdf name="b" type="BSDF">
          <input name="color" type="color3" nodename="dots"/>
          <input name="roughness" type="float" value="0.9"/></oren_nayar_diffuse_bsdf>
        <surface name="s" type="surfaceshader"><input name="bsdf" type="BSDF" nodename="b"/></surface>"#;
    const GLASS: &str = r#"
        <standard_surface name="s" type="surfaceshader">
          <input name="base_color" type="color3" value="0.1,0.1,0.9"/>
          <input name="transmission" type="float" value="1"/>
          <input name="transmission_color" type="color3" value="0.9,0.7,0.3"/>
          <input name="specular_IOR" type="float" value="1.4"/>
          <input name="specular_roughness" type="float" value="0.1"/></standard_surface>"#;
    const HOLES: &str = r#"
        <image name="dots" type="color4"><input name="file" type="filename" value="dots"/></image>
        <convert name="color" type="color3"><input name="in" type="color4" nodename="dots"/></convert>
        <extract name="alpha" type="float"><input name="in" type="color4" nodename="dots"/>
          <input name="index" type="integer" value="3"/></extract>
        <gltf_pbr name="s" type="surfaceshader">
          <input name="base_color" type="color3" nodename="color"/>
          <input name="metallic" type="float" value="0"/>
          <input name="alpha" type="float" nodename="alpha"/>
          <input name="alpha_mode" type="integer" value="1"/></gltf_pbr>"#;
    const GLOW: &str = r#"
        <noise3d name="n" type="float"/>
        <absval name="a" type="float"><input name="in" type="float" nodename="n"/></absval>
        <standard_surface name="s" type="surfaceshader">
          <input name="emission" type="float" nodename="a"/>
          <input name="emission_color" type="color3" value="4,2,1"/></standard_surface>"#;
    let scene = row(vec![
        plain([0.6, 0.5, 0.4]),
        plain([0.5; 3]),
        plain([0.5; 3]),
        plain([0.5; 3]),
    ]);
    let first = [(1, TILES), (2, DISNEY), (3, CLAY), (4, GLASS)];
    compare_graphs("graphs in daylight", scene.clone(), day(), &first);
    compare_graphs("graphs and lamps", scene.clone(), lamps(), &first);
    // The floor keeps its material.
    let second = [(2, HOLES), (3, GLOW), (4, TILES)];
    compare_graphs("holes and glow", scene, lamps(), &second);
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn layered_and_mixed_graphs_agree_in_pictures() {
    const BRUSHED: &str = r#"
        <standard_surface name="s" type="surfaceshader">
          <input name="base_color" type="color3" value="0.9,0.7,0.4"/>
          <input name="metalness" type="float" value="0.8"/>
          <input name="specular_roughness" type="float" value="0.5"/>
          <input name="specular_anisotropy" type="float" value="0.8"/>
          <input name="specular_rotation" type="float" value="0.1"/>
          <input name="thin_film_thickness" type="float" value="420"/></standard_surface>"#;
    const VELVET: &str = r#"
        <open_pbr_surface name="s" type="surfaceshader">
          <input name="base_color" type="color3" value="0.5,0.05,0.1"/>
          <input name="base_diffuse_roughness" type="float" value="0.8"/>
          <input name="fuzz_weight" type="float" value="0.9"/>
          <input name="fuzz_color" type="color3" value="0.9,0.6,0.7"/>
          <input name="thin_film_weight" type="float" value="0.5"/>
          <input name="coat_weight" type="float" value="0.5"/>
          <input name="coat_color" type="color3" value="0.5,0.9,0.7"/>
          <input name="coat_roughness" type="float" value="0.3"/></open_pbr_surface>"#;
    const WAX: &str = r#"
        <standard_surface name="s" type="surfaceshader">
          <input name="subsurface" type="float" value="0.9"/>
          <input name="subsurface_color" type="color3" value="0.9,0.6,0.4"/>
          <input name="subsurface_radius" type="color3" value="1,0.4,0.2"/>
          <input name="subsurface_scale" type="float" value="0.2"/>
          <input name="sheen" type="float" value="0.5"/>
          <input name="sheen_roughness" type="float" value="0.4"/></standard_surface>"#;
    const PRISM: &str = r#"
        <standard_surface name="s" type="surfaceshader">
          <input name="transmission" type="float" value="1"/>
          <input name="specular_roughness" type="float" value="0.15"/>
          <input name="transmission_dispersion" type="float" value="15"/></standard_surface>"#;
    // Lacquer of its own relief on metal and clay, all apart.
    const LAYERS: &str = r#"
        <fractal3d name="n" type="float"><input name="amplitude" type="float" value="0.5"/></fractal3d>
        <bump name="relief" type="vector3"><input name="height" type="float" nodename="n"/>
          <input name="scale" type="float" value="0.3"/></bump>
        <facingratio name="facing" type="float"/>
        <conductor_bsdf name="metal" type="BSDF"><input name="roughness" type="vector2" value="0.1,0.3"/>
          <input name="normal" type="vector3" nodename="relief"/></conductor_bsdf>
        <burley_diffuse_bsdf name="clay" type="BSDF"><input name="color" type="color3" value="0.1,0.5,0.7"/>
          <input name="roughness" type="float" value="0.6"/></burley_diffuse_bsdf>
        <mix name="both" type="BSDF"><input name="fg" type="BSDF" nodename="metal"/>
          <input name="bg" type="BSDF" nodename="clay"/><input name="mix" type="float" nodename="facing"/></mix>
        <dielectric_bsdf name="lacquer" type="BSDF"><input name="weight" type="float" value="0.9"/>
          <input name="tint" type="color3" value="1,0.8,0.6"/>
          <input name="roughness" type="vector2" value="0.05,0.05"/></dielectric_bsdf>
        <layer name="l" type="BSDF"><input name="top" type="BSDF" nodename="lacquer"/>
          <input name="base" type="BSDF" nodename="both"/></layer>
        <sheen_bsdf name="dust" type="BSDF"><input name="weight" type="float" value="0.5"/></sheen_bsdf>
        <layer name="all" type="BSDF"><input name="top" type="BSDF" nodename="dust"/>
          <input name="base" type="BSDF" nodename="l"/></layer>
        <uniform_edf name="e" type="EDF"><input name="color" type="color3" value="0.1,0,0.1"/></uniform_edf>
        <surface name="s" type="surfaceshader"><input name="bsdf" type="BSDF" nodename="all"/>
          <input name="edf" type="EDF" nodename="e"/></surface>"#;
    const THIN: &str = r#"
        <translucent_bsdf name="leaf" type="BSDF"><input name="color" type="color3" value="0.3,0.8,0.1"/></translucent_bsdf>
        <dielectric_bsdf name="pass" type="BSDF"><input name="scatter_mode" type="string" value="T"/>
          <input name="tint" type="color3" value="0.9,0.9,0.5"/></dielectric_bsdf>
        <subsurface_bsdf name="flesh" type="BSDF"><input name="color" type="color3" value="0.7,0.4,0.3"/>
          <input name="radius" type="color3" value="0.2,0.1,0.05"/></subsurface_bsdf>
        <mix name="a" type="BSDF"><input name="fg" type="BSDF" nodename="leaf"/>
          <input name="bg" type="BSDF" nodename="pass"/><input name="mix" type="float" value="0.4"/></mix>
        <mix name="b" type="BSDF"><input name="fg" type="BSDF" nodename="flesh"/>
          <input name="bg" type="BSDF" nodename="a"/><input name="mix" type="float" value="0.5"/></mix>
        <surface name="s" type="surfaceshader"><input name="bsdf" type="BSDF" nodename="b"/></surface>"#;
    const WHOLE: &str = r#"
        <checkerboard name="c" type="color3"><input name="uvtiling" type="vector2" value="6,6"/></checkerboard>
        <extract name="m" type="float"><input name="in" type="color3" nodename="c"/></extract>
        <multiply name="t" type="float"><input name="in1" type="float" nodename="m"/>
          <input name="in2" type="float" value="0.7"/></multiply>
        <gltf_pbr name="x" type="surfaceshader"><input name="base_color" type="color3" value="0.8,0.5,0.2"/>
          <input name="roughness" type="float" value="0.3"/></gltf_pbr>
        <disney_principled name="y" type="surfaceshader"><input name="baseColor" type="color3" value="0.2,0.3,0.8"/>
          <input name="anisotropic" type="float" value="0.6"/><input name="sheen" type="float" value="0.6"/></disney_principled>
        <surface_unlit name="z" type="surfaceshader"><input name="emission_color" type="color3" value="0.3,0.3,0.1"/>
          <input name="opacity" type="float" value="0.6"/></surface_unlit>
        <mix name="w" type="surfaceshader"><input name="fg" type="surfaceshader" nodename="x"/>
          <input name="bg" type="surfaceshader" nodename="y"/><input name="mix" type="float" nodename="t"/></mix>
        <mix name="s" type="surfaceshader"><input name="fg" type="surfaceshader" nodename="z"/>
          <input name="bg" type="surfaceshader" nodename="w"/><input name="mix" type="float" value="0.3"/></mix>"#;
    let scene = row(vec![plain([0.5; 3]); 4]);
    let first = [(1, BRUSHED), (2, VELVET), (3, WAX), (4, PRISM)];
    compare_graphs("surface models in daylight", scene.clone(), day(), &first);
    compare_graphs("surface models and lamps", scene.clone(), lamps(), &first);
    let second = [(1, LAYERS), (2, THIN), (3, WHOLE)];
    let named = second.map(|(id, text)| (id, text.replace(r#"name="s""#, r#"name="all_of_it""#)));
    let named: Vec<_> = named
        .iter()
        .map(|(id, text)| {
            (
                *id,
                format!(
                    r#"{text}<surfacematerial name="outside" type="material"><input name="surfaceshader" type="surfaceshader" nodename="all_of_it"/></surfacematerial>"#
                ),
            )
        })
        .collect();
    let second: Vec<_> = named
        .iter()
        .map(|(id, text)| (*id, text.as_str()))
        .collect();
    compare_graphs("mixtures in daylight", scene.clone(), day(), &second);
    compare_graphs("mixtures and lamps", scene, lamps(), &second);
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn fog_agrees_around_and_beside_the_camera() {
    let fog = |absorption, scattering, g, emission| {
        format!(
            r#"<anisotropic_vdf name="vdf" type="VDF">
                 <input name="absorption" type="vector3" value="{absorption}"/>
                 <input name="scattering" type="vector3" value="{scattering}"/>
                 <input name="anisotropy" type="float" value="{g}"/></anisotropic_vdf>
               <uniform_edf name="edf" type="EDF">
                 <input name="color" type="color3" value="{emission}"/></uniform_edf>
               <volume name="v" type="volumeshader">
                 <input name="vdf" type="VDF" nodename="vdf"/>
                 <input name="edf" type="EDF" nodename="edf"/></volume>
               <volumematerial name="m" type="material">
                 <input name="volumeshader" type="volumeshader" nodename="v"/></volumematerial>"#
        )
    };
    let glass = Material {
        transmission: 1.,
        roughness: 0.02,
        ..plain([0.8, 0.95, 0.9])
    };
    let glow = Material {
        emission: [0.9, 0.5, 0.2],
        ..plain([0.3; 3])
    };
    let mut scene = row(vec![
        plain([0.6, 0.5, 0.4]),
        glass,
        glow,
        plain([0.2, 0.4, 0.8]),
    ]);
    scene
        .meshes
        .push(body(8, [-1.5, -0.55, -0.6], [0.3, 0.7, 0.6]));
    scene.meshes.push(body(9, [0.35, -2., -3.], [4., 3., 5.]));
    let thick = fog("0.1,0.3,0.6", "0.9,0.7,0.5", "0.5", "0.02,0.01,0.0");
    let thin = fog("0.02,0.01,0", "0.1,0.15,0.3", "-0.3", "0,0,0");
    let bodies = [(8, thick.as_str()), (9, thin.as_str())];
    compare_graphs("fog in daylight", scene.clone(), day(), &bodies);
    compare_graphs("fog and lamps", scene, lamps(), &bodies);
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn even_numbers_and_early_ends_bring_the_same_light() {
    let scene = || {
        let metal = Material {
            roughness: 0.3,
            metallic: 1.,
            ..plain([0.9, 0.6, 0.2])
        };
        row(vec![plain([0.6, 0.5, 0.4]), metal, plain([0.2, 0.4, 0.8])])
    };
    compare("Halton numbers", scene(), lamps(), |job| {
        job.view.sampler = crate::Sampler::Halton;
    });
    let mut renderer = Renderer::with_space(scene(), lamps(), ColorSpace::AcesCg).unwrap();
    let truth = gpu(&mut renderer, &job(RenderDevice::Gpu, 8192));
    let mut error = |sampler| {
        let mut job = job(RenderDevice::Gpu, 128);
        job.view.sampler = sampler;
        let frame = gpu(&mut renderer, &job);
        let squares = frame.pixels().zip(truth.pixels());
        squares
            .map(|(a, b)| (Vec4::from(a) - Vec4::from(b)).length_squared())
            .sum::<f32>()
    };
    let (even, independent) = (
        error(crate::Sampler::Halton),
        error(crate::Sampler::Independent),
    );
    eprintln!("Squared error {even} with even numbers, {independent} without");
    assert!(even < 0.8 * independent);

    let mut early = job(RenderDevice::Cpu, 2048);
    early.noise_threshold = Some(0.02);
    let slow = renderer.render(&early, |_, _| true).unwrap().unwrap();
    early.device = RenderDevice::Gpu;
    let fast = gpu(&mut renderer, &early);
    let all = u64::from(SIZE * SIZE) * 2048;
    eprintln!("{} of {all} paths", fast.report.paths);
    assert!(fast.report.paths < all * 9 / 10);
    let passes = fast.passes.as_ref().unwrap();
    let paths: u64 = passes.iter().map(|p| u64::from(p.samples)).sum();
    assert_eq!(paths, fast.report.paths);
    assert!(passes.iter().all(|p| (64..=2048).contains(&p.samples)));
    let light = |frame: &Frame| {
        let sum: Vec3 = frame.pixels().map(|p| Vec3::from_slice(&p)).sum();
        sum.element_sum()
    };
    eprintln!(
        "{} paths on the host; light {} there, {} here, {} in truth",
        slow.report.paths,
        light(&slow),
        light(&fast),
        light(&truth)
    );
    agree("early ends", &fast, &slow);
    // Paths so rare that a pixel cannot know of them are missing in both.
    assert!((light(&fast) / light(&truth) - 1.).abs() < 0.015);

    // Nothing is left to do after the first samples of an even picture.
    let mut plain = Renderer::new(Scene::default(), Lights::default()).unwrap();
    early.settings.denoise = true;
    early.passes = false;
    let frame = gpu(&mut plain, &early);
    assert!(frame.pixels().all(|p| p == [1.; 4]));
    assert!(frame.report.paths < u64::from(SIZE * SIZE) * 128);
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn an_empty_scene_shows_its_surroundings() {
    let empty = Renderer::new(Scene::default(), Lights::default());
    let frame = gpu(&mut empty.unwrap(), &job(RenderDevice::Gpu, 4));
    assert!(frame.pixels().all(|p| p == [1.; 4]));
}

/// Each source, lobe and object must have the same share of the light as on the CPU. How
/// much two pictures may differ is told by two of the CPU.
#[test]
#[ignore = "requires a hardware compute adapter"]
fn the_light_of_each_source_is_kept_apart() {
    // Highlights smaller than a pixel would leave the comparison to chance.
    let leaf = Body {
        through: 0.6,
        far_color: [0.4, 0.8, 0.1],
        scatter: 0.3,
        reach: [0.1; 3],
        ..Default::default()
    };
    let mut scene = row(vec![
        plain([0.6, 0.5, 0.4]),
        Material {
            roughness: 0.4,
            coat: 0.8,
            coat_roughness: 0.4,
            ..plain([0.8, 0.5, 0.4])
        },
        Material {
            transmission: 1.,
            roughness: 0.4,
            ..plain([0.8, 0.95, 0.9])
        },
        Material {
            emission: [0.8, 0.4, 0.1],
            ..plain([0.3; 3])
        },
    ]);
    scene.materials.push(Material {
        body: leaf,
        ..plain([0.2, 0.6, 0.1])
    });
    let sheet = [
        [-0.6, 0.2, 0.5],
        [0.6, 0.2, 0.5],
        [0.6, 0.8, 0.3],
        [-0.6, 0.8, 0.3],
    ];
    scene.meshes.push(quad(7, sheet, 4));
    let mut renderer = Renderer::with_space(scene, lamps(), ColorSpace::AcesCg).unwrap();
    let mut map = |device, seed| {
        let mut job = job(device, 512);
        job.settings.seed = seed;
        renderer.lightmap(&job, |_, _| true).unwrap().unwrap()
    };
    let fast = map(RenderDevice::Gpu, 1);
    assert!(!fast.report.device.contains("hybrid"));
    let slow = [map(RenderDevice::Cpu, 2), map(RenderDevice::Cpu, 3)];
    let names = fast.sources().to_vec();
    assert_eq!(names, slow[0].sources());
    // Nothing is lost between the parts and the picture.
    let neutral = LightMix {
        objects: [(1, [("lamp_0".to_string(), [1.; 3])].into())].into(),
        ..Default::default()
    };
    let whole = fast.pixels(&LightMix::default()).unwrap();
    for (a, b) in fast.pixels(&neutral).unwrap().iter().zip(&whole) {
        for (a, b) in a.iter().zip(b) {
            assert!((a - b).abs() < 1e-3 * b.abs().max(0.01), "{a} {b}");
        }
    }
    let light: f32 = whole.iter().flat_map(|p| &p[..3]).sum();
    let blocks = |map: &FrameLightmap, mix: &LightMix| {
        let pixels = map.pixels(mix).unwrap();
        let mut blocks = vec![Vec3::ZERO; 64];
        for (i, p) in pixels.iter().enumerate() {
            let (x, y) = (i % SIZE as usize, i / SIZE as usize);
            blocks[y / 5 * 8 + x / 5] += Vec4::from(*p).truncate();
        }
        blocks
    };
    let check = |label: String, mix: LightMix| {
        let [a, b, c] = [&fast, &slow[0], &slow[1]].map(|map| blocks(map, &mix));
        let differ = |a: &[Vec3], b: &[Vec3]| -> f32 {
            a.iter().zip(b).map(|(a, b)| a.distance_squared(*b)).sum()
        };
        let sum = |a: &[Vec3]| a.iter().map(|v| v.element_sum()).sum::<f32>();
        let usual = differ(&b, &c);
        let other = 0.5 * (differ(&a, &b) + differ(&a, &c));
        let share = sum(&a) / light;
        let bias = (sum(&a) - 0.5 * (sum(&b) + sum(&c))) / light;
        eprintln!(
            "{label}: {:.2} % of the light, off by {:.3} %, spread {:.2}",
            100. * share,
            100. * bias,
            other / usual.max(1e-12)
        );
        assert!(
            bias.abs() < 0.004 && other < 2.5 * usual + 1e-5 * light,
            "{label}"
        );
    };
    for (i, name) in names.iter().enumerate() {
        for indirect in [0., 1.] {
            for lobe in 0..3 {
                let [diffuse, specular, transmission] =
                    std::array::from_fn(|j| f32::from(u8::from(j == lobe)));
                let others = names.iter().enumerate().filter(|(j, _)| *j != i);
                let mix = LightMix {
                    sources: others.map(|(_, name)| (name.clone(), [0.; 3])).collect(),
                    direct: 1. - indirect,
                    indirect,
                    diffuse,
                    specular,
                    transmission,
                    ..Default::default()
                };
                let way = ["diffuse", "specular", "transmitted"][lobe];
                check(format!("{name} {way}, indirect {indirect}"), mix);
            }
        }
    }
    for id in [1, 3, 7] {
        let mix = LightMix {
            objects: [(id, [("lamp_1".to_string(), [0.; 3])].into())].into(),
            ..Default::default()
        };
        check(format!("without the lamp on {id}"), mix);
    }
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn other_values_of_materials_look_like_another_scene() {
    let red = plain([0.8, 0.1, 0.1]);
    let looks = [
        // Values alone, which the card takes without another copy.
        vec![
            plain([0.2, 0.3, 0.7]),
            Material {
                metallic: 1.,
                roughness: 0.2,
                ..red.clone()
            },
        ],
        // One begins to glow and the other lets light pass.
        vec![
            Material {
                emission: [0.5, 2., 1.],
                ..red.clone()
            },
            Material {
                transmission: 1.,
                ..red.clone()
            },
        ],
        vec![red.clone(), red.clone()],
    ];
    let scene = |looks: &[Material]| row(looks.to_vec());
    let pixels = |r: &mut Renderer, device| {
        let frame = r.render(&job(device, 8), |_, _| true).unwrap().unwrap();
        frame.pixels().collect::<Vec<_>>()
    };
    let new = |looks: &[Material]| {
        Renderer::with_space(scene(looks), lamps(), ColorSpace::AcesCg).unwrap()
    };
    let mut renderer = new(&[red.clone(), red.clone()]);
    pixels(&mut renderer, RenderDevice::Gpu);
    for looks in looks {
        renderer.set_looks(looks.clone()).unwrap();
        for device in [RenderDevice::Cpu, RenderDevice::Gpu] {
            let fresh = pixels(&mut new(&looks), device);
            assert!(pixels(&mut renderer, device) == fresh, "{device:?}");
        }
    }
    let wrong = Material {
        roughness: 2.,
        ..red.clone()
    };
    assert!(renderer.set_looks(vec![red.clone(), wrong]).is_err());
    assert!(renderer.set_looks(vec![red]).is_err());
    assert_eq!(renderer.looks()[0].base_color[0], 0.8);
}
