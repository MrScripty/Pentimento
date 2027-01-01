//! Saved project → command → decoded image. No graphics device for CPU jobs.
#![cfg(all(feature = "agent", not(target_arch = "wasm32")))]

use pentimento_renderer::ColorSpace;
use pentimento_scene::{RenderOptions, agent::Session};
use serde_json::json;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const BINARY: &str = env!("CARGO_BIN_EXE_pentimento-render");
const CERAMIC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/rendering/ceramic.mtlx"
);

struct Scene(PathBuf);

impl Scene {
    fn new(label: &str) -> Self {
        Self::with_edits(
            label,
            vec![json!({"op":"add","kind":"Sphere","position":[0,0,0],"name":"Porcelain"})],
        )
    }

    fn with_edits(label: &str, mut edits: Vec<serde_json::Value>) -> Self {
        let dir = std::env::temp_dir().join(format!("Pentimento {label} {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut session = Session::default();
        edits.extend([
            json!({"op":"camera","camera":{"target":[0,0,0],"distance":2.5,"yaw":0.4,"pitch":0.2}}),
            json!({"op":"render_profile","settings":{"renderer":"PathTracer","width":48,"height":32,
                    "samples":4,"bounces":3,"seed":7,"denoise":false,"transparent":true}}),
        ]);
        for command in [
            json!({"op":"edit","edits":edits}),
            json!({"op":"save","path":dir.join("test.pentimento")}),
            json!({"op":"render_project","path":dir.join("reference.png")}),
        ] {
            let request = json!({"version":1,"request_id":"source","command":command});
            session.request_json(&request.to_string()).result.unwrap();
        }
        Self(dir)
    }

    fn command(&self, output: &str) -> Command {
        let mut command = Command::new(BINARY);
        command
            .current_dir(&self.0)
            .args(["test.pentimento", output]);
        command
    }

    fn render(&self, output: &str, args: &[&str]) -> String {
        let result = self.command(output).args(args).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn channels(path: &Path, space: ColorSpace) -> HashMap<String, Vec<f32>> {
    let image = exr::prelude::read_first_flat_layer_from_file(path).unwrap();
    let colors = image.attributes.chromaticities.unwrap();
    assert_eq!(colors, space.chromaticities());
    image
        .layer_data
        .channel_data
        .list
        .iter()
        .map(|channel| {
            (
                channel.name.to_string(),
                channel.sample_data.values_as_f32().collect(),
            )
        })
        .collect()
}

#[test]
fn cpu_preserves_project_camera_and_material_override_is_local_to_the_shot() {
    let scene = Scene::new("adaptive");
    let project = scene.0.join("test.pentimento");
    let original = fs::read(&project).unwrap();
    scene.render("cpu.png", &[]);
    let reference = fs::read(scene.0.join("reference.png")).unwrap();
    assert_eq!(fs::read(scene.0.join("cpu.png")).unwrap(), reference);
    scene.render("ceramic.png", &["--material", "1", CERAMIC]);
    let rendered = image::open(scene.0.join("ceramic.png"))
        .unwrap()
        .into_rgba8();
    let plain = image::load_from_memory(&reference).unwrap().into_rgba8();
    assert_eq!(rendered.dimensions(), (48, 32));
    assert_ne!(plain, rendered);
    assert_eq!(rendered.get_pixel(0, 0)[3], 0);
    assert_eq!(rendered.get_pixel(24, 16)[3], 255);
    scene.render(
        "passes.exr",
        &[
            "--passes",
            "--noise",
            "0.001",
            "--samples",
            "32",
            "--named-material",
            "1",
            "ceramic",
            CERAMIC,
        ],
    );
    let channels = channels(&scene.0.join("passes.exr"), ColorSpace::Rec709);
    assert_eq!(channels["samples"][0], 16.);
    assert!(channels["samples"].contains(&32.));
    let center = 16 * 48 + 24;
    assert_eq!(channels["coverage"][center], 1.);
    assert!(channels["Z"][center] > 0.);
    assert!(channels["albedo.B"][center] > 0.);
    assert!(channels["indirect.G"].iter().any(|&x| x > 0.));
    for ((&beauty, first), indirect) in channels["R"]
        .iter()
        .zip(&channels["first.R"])
        .zip(&channels["indirect.R"])
    {
        let sum = first + indirect;
        assert!((beauty - sum).abs() <= 1e-5 * beauty.max(1.));
    }
    assert_eq!(fs::read(project).unwrap(), original);
}

#[test]
fn selected_animation_samples_the_saved_rig_at_shot_time() {
    let scene = Scene::with_edits(
        "pose",
        vec![
            json!({"op":"mesh","name":"Panel","position":[0,0,0],
            "mesh":{"positions":[[-0.4,-0.4,0],[0.4,-0.4,0],[0,0.4,0]],"indices":[0,1,2]}}),
            json!({"op":"rig","id":"1","rig":{
            "bones":[{"name":"Root"}],
            "joints":[[0,0,0,0],[0,0,0,0],[0,0,0,0]],
            "weights":[[1,0,0,0],[1,0,0,0],[1,0,0,0]],
            "clips":[{"name":"Lift","tracks":[{"target":{"property":"translation","bone":0},
                "times":[0,1],"values":[0,0,0,0,10,0]}]}]}}),
        ],
    );
    for seconds in ["0", "1"] {
        scene.render(
            &format!("{seconds}.png"),
            &["--seconds", seconds, "--clip", "1", "Lift"],
        );
    }
    let alpha = |t| {
        image::open(scene.0.join(format!("{t}.png")))
            .unwrap()
            .into_rgba8()
            .pixels()
            .map(|p| p[3])
            .max()
            .unwrap()
    };
    assert_eq!(alpha(0), 255);
    assert_eq!(alpha(1), 0);
}

#[test]
fn denoising_changes_only_beauty_and_preserves_all_raw_channels() {
    let scene = Scene::new("denoise");
    scene.render("raw.exr", &["--passes"]);
    scene.render("filtered.exr", &["--passes", "--denoise"]);
    let raw = channels(&scene.0.join("raw.exr"), ColorSpace::Rec709);
    let filtered = channels(&scene.0.join("filtered.exr"), ColorSpace::Rec709);
    assert_eq!(raw.len(), 22);
    assert_eq!(filtered.len(), raw.len());
    for (name, values) in raw {
        if matches!(name.as_str(), "R" | "G" | "B") {
            assert_ne!(values, filtered[&name]);
        } else {
            assert_eq!(values, filtered[&name], "{name}");
        }
    }
}

#[test]
fn requesting_an_absent_adapter_never_substitutes_cpu() {
    let scene = Scene::new("missing-gpu");
    let error = scene
        .command("gpu.png")
        .args(["--device", "gpu"])
        .env(
            "WGPU_ADAPTER_NAME",
            "pentimento deliberately absent adapter",
        )
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("GPU"));
    assert!(!scene.0.join("gpu.png").exists());
}

#[test]
fn failure_and_cancellation_never_publish() {
    let scene = Scene::new("cancel");
    let project = scene.0.join("test.pentimento");
    let dest = scene.0.join("out.png");
    let mut calls = 0;
    let result = RenderOptions::default()
        .render_file(&project, &dest, |_, _| {
            calls += 1;
            calls < 3
        })
        .unwrap();
    assert!(result.is_none());
    assert!(!dest.exists());
    let error = scene
        .command("out.png")
        .args(["--material", "99", CERAMIC])
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(
        String::from_utf8_lossy(&error.stderr)
            .contains("No visible renderable object with project ID 99")
    );
    assert!(!dest.exists());
    fs::write(&dest, b"untouched").unwrap();
    assert!(!scene.command("out.png").output().unwrap().status.success());
    assert_eq!(fs::read(dest).unwrap(), b"untouched");
}

#[test]
#[ignore = "requires a hardware compute adapter"]
fn hardware_wavefront_matches_cpu_with_materialx_and_indirect_light() {
    for space in ["rec709", "acescg"] {
        compare_devices(space);
    }
}

fn compare_devices(space: &str) {
    let scene = Scene::new("hardware");
    for device in ["cpu", "gpu"] {
        let report = scene.render(
            &format!("{device}.exr"),
            &[
                "--passes",
                "--device",
                device,
                "--working-space",
                space,
                "--output-space",
                space,
                "--material",
                "1",
                CERAMIC,
            ],
        );
        eprintln!("{report}");
        if device == "gpu" {
            assert!(report.contains("GPU (hybrid)"));
        }
    }
    let cpu = channels(&scene.0.join("cpu.exr"), space.parse().unwrap());
    let gpu = channels(&scene.0.join("gpu.exr"), space.parse().unwrap());
    for channel in ["A", "Z", "albedo.R", "R", "G", "B", "indirect.G"] {
        let energy: f32 = cpu[channel].iter().sum();
        assert!(energy > 0., "{channel}");
        let error: f32 = cpu[channel]
            .iter()
            .zip(&gpu[channel])
            .map(|(a, b)| (a - b).abs())
            .sum();
        // Subpixel triangle-edge ties and floating-point rounding may differ.
        assert!(
            error / energy < 0.01,
            "{channel} relative error {}",
            error / energy
        );
    }
}

#[test]
fn project_worker_reuses_camera_and_keeps_command_overrides_local() {
    use std::{io::Write, process::Stdio};
    let scene = Scene::new("project-agent");
    let mut worker = scene
        .command("--serve")
        .args(["--working-space", "acescg", "--material", "1", CERAMIC])
        .args(["--image", "preview.png", "reference.png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let xml = r#"<materialx version="1.39">
        <image name="preview" type="color3">
            <input name="file" type="filename" value="preview.png"/>
        </image>
        <surface_unlit name="lit" type="surfaceshader">
            <input name="emission_color" type="color3" nodename="preview"/>
        </surface_unlit>
    </materialx>"#;
    let mut input = worker.stdin.take().unwrap();
    for (index, command) in [
        json!({"op":"describe"}),
        json!({"op":"render","size":[12,8],"samples":1}),
        json!({"op":"render","format":"exr"}),
        json!({"op":"render","size":[12,8],"samples":1}),
        json!({"op":"set_materials","materials":[{"object":1,"xml":xml}]}),
        json!({"op":"render","size":[12,8],"samples":1}),
    ]
    .into_iter()
    .enumerate()
    {
        writeln!(
            input,
            "{}",
            json!({"version":1,"request_id":index.to_string(),"command":command})
        )
        .unwrap();
    }
    drop(input);
    let output = worker.wait_with_output().unwrap();
    assert!(output.status.success());
    let replies: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 6);
    assert_eq!(replies[4]["result"]["bindings"], 1);
    assert_ne!(
        replies[1]["result"]["data_base64"],
        replies[5]["result"]["data_base64"]
    );
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply["request_id"], index.to_string());
        assert!(reply.get("error").is_none(), "{reply}");
    }
    assert_eq!(replies[0]["result"]["default_job"]["settings"]["width"], 48);
    assert_eq!(replies[1]["result"]["report"]["paths"], 96);
    assert_eq!(replies[2]["result"]["report"]["size"], json!([48, 32]));
    assert_eq!(replies[2]["result"]["report"]["working_space"], "acescg");
    assert_eq!(
        replies[1]["result"]["data_base64"],
        replies[3]["result"]["data_base64"]
    );
}

#[test]
fn scene_linear_output_preserves_color_metadata_and_ignores_view_controls() {
    let scene = Scene::new("gamut");
    for (name, space, red) in [
        ("cg", "acescg", (0.713, 0.293)),
        ("ap0", "aces2065-1", (0.7347, 0.2653)),
    ] {
        for stops in ["0", "2"] {
            scene.render(
                &format!("{name}{stops}.exr"),
                &[
                    "--working-space",
                    "acescg",
                    "--output-space",
                    space,
                    "--exposure-stops",
                    stops,
                ],
            );
        }
        let read = |n| {
            exr::prelude::read_first_flat_layer_from_file(scene.0.join(format!("{name}{n}.exr")))
                .unwrap()
        };
        let a = read(0);
        assert_eq!(
            a.attributes.chromaticities.unwrap().red,
            exr::math::Vec2(red.0, red.1)
        );
        assert_eq!(a.layer_data.channel_data, read(2).layer_data.channel_data);
    }
    for stops in ["0", "2"] {
        scene.render(
            &format!("display{stops}.png"),
            &[
                "--working-space",
                "acescg",
                "--tone",
                "aces",
                "--exposure-stops",
                stops,
            ],
        );
    }
    assert_ne!(
        fs::read(scene.0.join("display0.png")).unwrap(),
        fs::read(scene.0.join("display2.png")).unwrap()
    );
    for args in [
        ["--working-space", "aces2065-1"],
        ["--output-space", "acescg"],
        ["--tone", "unknown"],
    ] {
        assert!(
            !scene
                .command("bad.png")
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!scene.0.join("bad.png").exists());
    }
}

fn texture_command(
    session: &mut Session,
    command: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let request = json!({"version":1,"request_id":"color","command":command});
    session
        .request_json(&request.to_string())
        .result
        .map(|out| serde_json::to_value(out).unwrap())
        .map_err(|e| format!("{e:?}"))
}

fn assert_pixel(sample: &serde_json::Value, expected: [f32; 4]) {
    let actual: [f32; 4] = serde_json::from_value(sample["rgba"].clone()).unwrap();
    for (v, target) in actual.into_iter().zip(expected) {
        assert!((v - target).abs() < 0.0008, "{actual:?} vs {expected:?}");
    }
}

#[test]
fn p3_texture_survives_project_round_trip_and_render_while_data_stays_raw() {
    let files = Scene::new("p3-input");
    let path = files.0.join("red.png");
    let mut enc = png::Encoder::new(fs::File::create(&path).unwrap(), 8, 8);
    enc.set_color(png::ColorType::Rgba);
    let mut writer = enc.write_header().unwrap();
    writer
        .write_chunk(png::chunk::ChunkType(*b"cICP"), &[12, 13, 0, 1])
        .unwrap();
    writer
        .write_image_data(&[255, 0, 0, 255].repeat(64))
        .unwrap();
    writer.finish().unwrap();
    let base = json!({"op":"texture","id":"1","slot":"base_color","path":path});
    let data = json!({"op":"texture","id":"1","slot":"occlusion","path":path});
    let scene = Scene::with_edits(
        "p3-project",
        vec![
            json!({"op":"add","kind":"Sphere","position":[0,0,0],"name":"Red"}),
            base.clone(),
            data.clone(),
        ],
    );
    let mut session = Session::default();
    texture_command(
        &mut session,
        json!({"op":"open","path":scene.0.join("test.pentimento")}),
    )
    .unwrap();
    let sample = json!({"op":"sample_texture","id":"1","slot":"base_color","uv0":[0.5,0.5]});
    let mut ap1 = sample.clone();
    ap1["output_space"] = json!("acescg");
    let mut raw = sample.clone();
    raw["slot"] = json!("occlusion");
    let inspected = texture_command(&mut session, json!({"op":"inspect"})).unwrap();
    let maps = &inspected["objects"][0]["textures"];
    assert_eq!(maps[0]["bits_per_channel"], 16);
    assert_eq!(maps[1]["bits_per_channel"], 8);
    let p3_red = [0.735798, 0.04718, 0.003564, 1.];
    assert_pixel(
        &texture_command(&mut session, sample.clone()).unwrap(),
        [1.22494, -0.042057, -0.019638, 1.],
    );
    assert_pixel(&texture_command(&mut session, ap1.clone()).unwrap(), p3_red);
    assert_pixel(
        &texture_command(&mut session, raw.clone()).unwrap(),
        [1., 0., 0., 1.],
    );
    raw["output_space"] = json!("acescg");
    assert!(texture_command(&mut session, raw).is_err());
    let mut edited = base;
    edited["source_space"] = json!("srgb");
    let mut invalid = data;
    invalid["source_space"] = json!("srgb");
    assert!(texture_command(&mut session, json!({"op":"edit","edits":[edited,invalid]})).is_err());
    assert_pixel(&texture_command(&mut session, ap1).unwrap(), p3_red);
    texture_command(&mut session, json!({"op":"edit","edits":[edited]})).unwrap();
    assert_pixel(
        &texture_command(&mut session, sample).unwrap(),
        [1., 0., 0., 1.],
    );
    drop(files);
    scene.render("red.exr", &["--passes", "--output-space", "acescg"]);
    let channels = channels(&scene.0.join("red.exr"), ColorSpace::AcesCg);
    let center = 16 * 48 + 24;
    let red = channels["albedo.R"][center];
    assert!(red > 0.);
    for (channel, value) in [("albedo.G", p3_red[1]), ("albedo.B", p3_red[2])] {
        let ratio = channels[channel][center] / red;
        assert!(
            (ratio - value / p3_red[0]).abs() < 0.001,
            "{channel} = {ratio}"
        );
    }
}

#[test]
fn premultiplied_exr_texture_keeps_signed_hdr_and_linear_alpha() {
    let files = Scene::new("hdr-input");
    let path = files.0.join("hdr.exr");
    let texel = [1.5, -0.0625, 0.125, 0.5].map(exr::prelude::f16::from_f32);
    fs::write(
        &path,
        pentimento_renderer::encoding::exr_file(ColorSpace::AcesCg, &[texel; 256], 16, 16).unwrap(),
    )
    .unwrap();
    let scene = Scene::with_edits(
        "hdr-project",
        vec![
            json!({"op":"add","kind":"Sphere","position":[0,0,0],"name":"HDR"}),
            json!({"op":"material","id":"1","srgb":[1,1,1],"roughness":0.5,"metallic":0}),
            json!({"op":"texture","id":"1","slot":"base_color","path":path}),
        ],
    );
    drop(files);
    let mut session = Session::default();
    texture_command(
        &mut session,
        json!({"op":"open","path":scene.0.join("test.pentimento")}),
    )
    .unwrap();
    let sample = json!({"op":"sample_texture","id":"1","slot":"base_color","uv0":[0.5,0.5],"output_space":"acescg"});
    assert_pixel(
        &texture_command(&mut session, sample).unwrap(),
        [3., -0.125, 0.25, 0.5],
    );
    let layers = json!({"op":"layers","id":"1","size":[16,16],
        "edits":[{"op":"stroke","stroke":{"samples":[{"uv":[0.5,0.5]}],
            "radius":2,"rgba":[1,1,1,1]}}]});
    texture_command(&mut session, json!({"op":"edit","edits":[layers]})).unwrap();
    let export = json!({"op":"export_images","folder":scene.0,"id":"1","output_space":"acescg"});
    let exported = texture_command(&mut session, export.clone()).unwrap();
    let color = Path::new(exported["files"][0].as_str().unwrap());
    assert_eq!(color.extension().unwrap(), "exr");
    let rgba = channels(color, ColorSpace::AcesCg);
    for (channel, expected) in ["R", "G", "B", "A"].into_iter().zip(texel) {
        let actual = rgba[channel][0];
        assert!(
            (actual - expected.to_f32()).abs() < 0.001,
            "{channel} = {actual}"
        );
    }
    assert!(rgba["A"].iter().any(|&a| a > 0.9));
    assert!(texture_command(&mut session, export).is_err());
}
