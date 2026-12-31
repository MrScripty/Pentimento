#![cfg(not(target_arch = "wasm32"))]

use base64::prelude::{BASE64_STANDARD, Engine as _};
use pentimento_renderer::{Job, Lights, Renderer, Scene, agent::Session};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Cursor, Write},
    process::{Command, Stdio},
};

fn request(command: Value) -> String {
    json!({"version":1,"request_id":"frame","command":command}).to_string()
}

fn call(session: &mut Session, command: Value) -> Value {
    serde_json::from_str(&session.request_json(&request(command))).unwrap()
}

#[test]
fn worker_reuses_inline_textured_material_and_recovers_from_rejected_loads() {
    let mut worker = Command::new(env!("CARGO_BIN_EXE_pentimento-render-agent"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = worker.stdin.take().unwrap();
    let mut output = BufReader::new(worker.stdout.take().unwrap());
    let mut send = |command| {
        writeln!(input, "{}", request(command)).unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["version"], 1);
        assert_eq!(reply["request_id"], "frame");
        assert_ne!(reply.get("error").is_some(), reply.get("result").is_some());
        reply
    };

    let hello = send(json!({"op":"describe"}));
    assert_eq!(hello["result"]["loaded"], false);
    assert!(
        hello["result"]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op == "set_materials")
    );
    let reset = json!({"op":"set_materials","materials":[]});
    assert_eq!(send(reset.clone())["error"]["code"], "no_scene");
    let render = json!({"op":"render","size":[8,8],"samples":1,"job":{"settings":{"eye":[0,0,2],"transparent":true}}});
    assert_eq!(send(render.clone())["error"]["code"], "no_scene");
    let xml = r#"<materialx version="1.39">
        <image name="red" type="color3">
            <input name="file" type="filename" value="paint.png"/>
        </image>
        <surface_unlit name="shader" type="surfaceshader">
            <input name="emission_color" type="color3" nodename="red"/>
        </surface_unlit>
        <surfacematerial name="coating" type="material">
            <input name="surfaceshader" type="surfaceshader" nodename="shader"/>
        </surfacematerial>
    </materialx>"#;
    let mut load = json!({
        "op":"load",
        "scene":{
            "materials":[{}],
            "textures":[{"width":1,"height":1,"rgba":[255,0,0,255]}],
            "meshes":[{
                "id":7, "positions":[[-2,-2,0],[2,-2,0],[0,2,0]],
                "uvs":[[0,0],[1,0],[0.5,1]], "indices":[0,1,2]
            }]
        },
        "materials":[{"object":7,"name":"coating","xml":xml}],
        "images":[{"key":"paint.png","texture":0}]
    });
    let loaded = send(load.clone());
    assert_eq!(loaded["result"]["loaded"], true, "{loaded}");
    let info = send(json!({"op":"describe"}));
    assert_eq!(info["result"]["working_space"], "rec709");
    assert_eq!(
        info["result"]["working_spaces"],
        json!(["rec709", "acescg"])
    );
    assert_eq!(info["result"]["output_spaces"][2], "aces2065-1");
    let rendered = send(render.clone());
    assert_eq!(rendered["result"]["report"]["paths"], 64, "{rendered}");
    let bytes = BASE64_STANDARD
        .decode(rendered["result"]["data_base64"].as_str().unwrap())
        .unwrap();
    let mut png = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let mut rgba = [0; 8 * 8 * 4];
    png.next_frame(&mut rgba).unwrap();
    let center = &rgba[4 * (4 * 8 + 4)..][..4];
    assert!(
        center[0] > 128 && center[1] == 0 && center[2] == 0 && center[3] == 255,
        "{center:?}"
    );

    // Reset to the authored surface, then restore the override with no texture upload.
    let restore = json!({"op":"set_materials","materials":load["materials"]});
    assert_eq!(send(reset)["result"]["bindings"], 0);
    let base = send(render.clone());
    assert_ne!(
        base["result"]["data_base64"],
        rendered["result"]["data_base64"]
    );
    assert_eq!(send(restore.clone())["result"]["bindings"], 1);
    assert_eq!(send(render.clone()), rendered);

    // A valid replacement followed by an unknown target must leave the old graph active.
    let green = r#"<materialx version="1.39"><surface_unlit name="g" type="surfaceshader"><input name="emission_color" type="color3" value="0,1,0"/></surface_unlit></materialx>"#;
    for (object, xml) in [(42, green), (7, green), (42, "invalid XML")] {
        let invalid = json!({"op":"set_materials","materials":[{"object":7,"xml":green},{"object":object,"xml":xml}]});
        assert_eq!(send(invalid)["error"]["code"], "invalid_material");
        assert_eq!(send(render.clone()), rendered);
    }
    let missing_image = xml.replace("paint.png", "missing.png");
    let invalid = json!({"op":"set_materials","materials":[{"object":7,"xml":missing_image}]});
    assert_eq!(send(invalid)["error"]["code"], "invalid_material");
    assert_eq!(send(render.clone()), rendered);
    let authored = json!({"op":"load","scene":load["scene"]});
    load["images"] = json!([]);
    assert_eq!(send(load.clone())["error"]["code"], "invalid_material");
    load["scene"]["textures"][0]["width"] = json!(u32::MAX);
    assert_eq!(send(load)["error"]["code"], "invalid_scene");
    assert_eq!(send(render.clone()), rendered);
    let exr = send(
        json!({"op":"render","format":"exr","size":[3,2],"samples":1,"job":{"passes":true,"output_space":"acescg"}}),
    );
    let bytes = BASE64_STANDARD
        .decode(exr["result"]["data_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(&bytes[..4], &[0x76, 0x2f, 0x31, 0x01]);
    // A new scene does not inherit image keys from the previous load.
    assert_eq!(send(authored)["result"]["loaded"], true);
    assert_eq!(send(restore)["error"]["code"], "invalid_material");
    assert_eq!(send(render.clone()), base);
    assert_eq!(send(json!({"op":"clear"}))["result"]["loaded"], false);
    assert_eq!(send(render)["error"]["code"], "no_scene");
    drop(input);
    assert!(worker.wait().unwrap().success());
}

#[test]
fn project_image_keys_survive_override_replacement_and_release_on_clear() {
    use std::{collections::HashMap, sync::Arc};
    let scene = serde_json::from_value(json!({"materials":[{}],"meshes":[{
        "id":9, "positions":[[-2,-2,0],[2,-2,0],[0,2,0]],
        "uvs":[[0,0],[1,0],[0.5,1]], "indices":[0,1,2]
    }]}))
    .unwrap();
    let renderer = Renderer::new(scene, Lights::default()).unwrap();
    let image = Arc::new(image::DynamicImage::new_rgba8(1, 1));
    let weak = Arc::downgrade(&image);
    let mut session = Session::from_renderer(renderer, Job::default())
        .with_images(HashMap::from([("project.png".to_owned(), image)]));
    let xml = r#"<materialx version="1.39">
        <image name="paint" type="color3"><input name="file" type="filename" value="project.png"/></image>
        <surface_unlit name="shader" type="surfaceshader"><input name="emission_color" type="color3" nodename="paint"/></surface_unlit>
    </materialx>"#;
    let update = json!({"op":"set_materials","materials":[{"object":9,"xml":xml}]});
    assert_eq!(call(&mut session, update.clone())["result"]["bindings"], 1);
    assert_eq!(
        call(&mut session, json!({"op":"set_materials","materials":[]}))["result"]["bindings"],
        0
    );
    assert!(weak.upgrade().is_some());
    assert_eq!(call(&mut session, update)["result"]["bindings"], 1);
    assert_eq!(
        call(&mut session, json!({"op":"clear"}))["result"]["loaded"],
        false
    );
    assert!(weak.upgrade().is_none());
}

#[test]
fn stats_reports_linear_premultiplied_values_without_encoding() {
    let mut session = Session::default();
    let load = call(
        &mut session,
        json!({"op":"load","scene":{},"lights":{"environment":[2,1,0.5]}}),
    );
    assert_eq!(load["result"]["loaded"], true);
    let mut render = json!({"op":"render","size":[3,2],"samples":1,"format":"stats","job":{"settings":{"exposure":8}}});
    let reply = call(&mut session, render.clone());
    let result = &reply["result"];
    assert_eq!(result["report"]["paths"], 6, "{reply}");
    assert_eq!(result["format"], "stats");
    assert_eq!(result["mean_rgba"], json!([2.0, 1.0, 0.5, 1.0]));
    assert_eq!(result["peak_rgb"], json!([2.0, 1.0, 0.5]));
    assert!(result.get("data_base64").is_none());
    render["job"]["output_space"] = json!("aces2065-1");
    render["job"]["settings"]["transparent"] = json!(true);
    let reply = call(&mut session, render);
    assert_eq!(reply["result"]["report"]["output_space"], "aces2065-1");
    assert_eq!(reply["result"]["mean_rgba"], json!([0.0, 0.0, 0.0, 0.0]));
}

#[test]
fn project_jobs_use_ephemeral_overrides_and_only_successful_replacements_reset_defaults() {
    let renderer = Renderer::new(Scene::default(), Lights::default()).unwrap();
    let mut defaults = Job::default();
    defaults.settings.width = 3;
    defaults.settings.height = 5;
    defaults.settings.samples = 2;
    let mut session = Session::from_renderer(renderer, defaults.clone());
    let describe = json!({"op":"describe"});
    let custom = json!(defaults);
    assert_eq!(
        call(&mut session, describe.clone())["result"]["default_job"],
        custom
    );
    let full = json!({"op":"render"});
    let reduced = call(
        &mut session,
        json!({"op":"render","size":[2,4],"samples":1,"seed":16}),
    );
    assert_eq!(reduced["result"]["report"]["paths"], 8);
    let replaced = call(
        &mut session,
        json!({"op":"render","job":{"settings":{"width":1,"height":1}}}),
    );
    assert_eq!(
        replaced["result"]["report"]["paths"],
        Job::default().settings.samples
    );
    let rejected = call(&mut session, json!({"op":"load","scene":{"meshes":[{}]}}));
    assert_eq!(rejected["error"]["code"], "invalid_scene");
    assert_eq!(call(&mut session, full)["result"]["report"]["paths"], 30);
    let loaded = call(&mut session, json!({"op":"load","scene":{}}));
    assert_eq!(loaded["result"]["loaded"], true);
    assert_eq!(
        call(&mut session, describe)["result"]["default_job"],
        json!(Job::default())
    );
}

#[test]
fn reject_unknown_fields_positional_records_duplicate_keys_and_over_budget_jobs() {
    let mut session = Session::default();
    for malformed in [
        r#"{"version":1,"request_id":"frame","command":{"op":"describe","op":"clear"}}"#,
        r#"{"version":1,"request_id":"frame","command":{"op":"clear"},"unknown":0}"#,
        r#"{"version":1,"request_id":"","command":{"op":"clear"}}"#,
        r#"[1,"frame",{"op":"clear"}]"#,
        "{",
    ] {
        let reply: Value = serde_json::from_str(&session.request_json(malformed)).unwrap();
        assert_eq!(reply["error"]["code"], "invalid_request", "{malformed}");
    }
    let future = session.request_json(r#"{"version":2,"request_id":"v","command":42}"#);
    assert_eq!(
        serde_json::from_str::<Value>(&future).unwrap()["error"]["code"],
        "unsupported_version"
    );
    assert_eq!(
        call(&mut session, json!({"op":"save"}))["error"]["code"],
        "unsupported_operation"
    );
    for invalid in [
        json!({"op":"render","path":"out.png"}),
        json!({"op":"set_materials"}),
        json!({"op":"set_materials","materials":[],"images":[]}),
        json!({"op":"set_materials","materials":[[1,"xml",null]]}),
        json!({"op":"set_materials","materials":[{"object":1,"xml":"xml","path":"graph.mtlx"}]}),
        json!({"op":"load","scene":{"materials":[[]]}}),
        json!({"op":"render","job":{"view":[]}}),
        json!({"op":"render","job":{"settings":{"widht":10}}}),
        json!({"op":"render","job":{"output_space":"acescg"}}),
        json!({"op":"render","job":{"passes":true}}),
        json!({"op":"render","size":[100,0]}),
    ] {
        assert_eq!(
            call(&mut session, invalid.clone())["error"]["code"],
            "invalid_request",
            "{invalid}"
        );
    }
    for oversized in [
        json!({"op":"load","scene":{"materials":vec![json!({});4097]}}),
        json!({"op":"set_materials","materials":vec![json!({});257]}),
        json!({"op":"render","size":[u32::MAX,u32::MAX],"samples":u32::MAX}),
        json!({"op":"render","size":[8193,1]}),
        json!({"op":"render","size":[1024,1025],"job":{"passes":true},"format":"exr"}),
        json!({"op":"render","size":[2048,2048],"samples":65}),
        json!({"op":"render","job":{"settings":{"bounces":65}}}),
    ] {
        assert_eq!(
            call(&mut session, oversized)["error"]["code"],
            "limit_exceeded"
        );
    }
}

#[test]
fn signed_acescg_texture_reaches_linear_worker_output() {
    let mut session = Session::default();
    let load = call(
        &mut session,
        json!({
            "op":"load","working_space":"acescg",
            "scene":{
                "materials":[{"unlit":true,"base_texture":0}],
                "textures":[{"width":1,"height":1,"acescg":[[3.0,-0.125,0.25,1.0]]}],
                "meshes":[{"id":7,"positions":[[-20,-20,0],[20,-20,0],[0,20,0]],
                    "uvs":[[0,0],[1,0],[0.5,1]],"indices":[0,1,2]}]
            }
        }),
    );
    assert_eq!(load["result"]["loaded"], true, "{load}");
    let reply = call(
        &mut session,
        json!({"op":"render","size":[4,4],"samples":1,"format":"stats",
        "job":{"settings":{"eye":[0,0,2]},"output_space":"acescg"}}),
    );
    let mean: [f32; 4] = serde_json::from_value(reply["result"]["mean_rgba"].clone()).unwrap();
    for (actual, expected) in mean.into_iter().zip([3., -0.125, 0.25, 1.]) {
        assert!((actual - expected).abs() < 1e-5, "{reply}");
    }
}

fn assert_exr(reply: &Value) {
    assert_eq!(reply["result"]["format"], "exr", "{reply}");
    let bytes = BASE64_STANDARD
        .decode(reply["result"]["data_base64"].as_str().unwrap())
        .unwrap();
    assert_eq!(&bytes[..4], &[0x76, 0x2f, 0x31, 0x01]);
}

#[test]
fn uv_bake_uses_explicit_corner_uvs_without_replacing_a_camera_lightmap() {
    let mut session = Session::default();
    let scene = json!({
        "materials":[{}],
        "meshes":[{"id":9,"positions":[[0,0,0],[1,0,0],[0,1,0]],"indices":[0,1,2]}]
    });
    assert_eq!(
        call(&mut session, json!({"op":"load","scene":scene}))["result"]["loaded"],
        true
    );
    let camera = call(
        &mut session,
        json!({"op":"lightmap","size":[2,3],"samples":1}),
    );
    assert_eq!(
        camera["result"]["report"]["size"],
        json!([2, 3]),
        "{camera}"
    );
    let mut bake = json!({"op":"bake","settings":{"object":9,"width":8,"height":8,
        "samples":2,"padding":0,"seconds":0.25,"uvs":[[0,0],[1,0],[0,1]],"output_space":"acescg"}});
    let file = call(&mut session, bake.clone());
    assert_exr(&file);
    let result = &file["result"];
    assert_eq!(result["object"], 9);
    assert_eq!(result["report"]["size"], json!([8, 8]));
    assert_eq!(result["report"]["output_space"], "acescg");
    assert!(result["report"]["paths"].as_u64().unwrap() > 0);
    bake["format"] = json!("stats");
    let summary = call(&mut session, bake.clone());
    assert_eq!(summary["result"]["report"], result["report"]);
    let coverage = summary["result"]["mean_rgba"][3].as_f64().unwrap();
    assert!((0.35..0.65).contains(&coverage), "{summary}");
    bake["settings"]["object"] = json!(99);
    assert!(call(&mut session, bake).get("error").is_some());
    assert_eq!(call(&mut session, json!({"op":"relight"})), camera);
}

#[test]
fn camera_lightmap_reuse_and_invalidation_are_transactional() {
    let mut session = Session::default();
    let load = json!({"op":"load","scene":{},"lights":{"environment":[2,1,0.5]}});
    let empty = json!({"op":"relight"});
    let describe = json!({"op":"describe"});
    let capture =
        json!({"op":"lightmap","size":[3,2],"samples":1,"job":{"passes":true,"denoise":true}});
    for reset in [
        json!({"op":"set_materials","materials":[]}),
        load.clone(),
        json!({"op":"clear"}),
    ] {
        assert_eq!(call(&mut session, load.clone())["result"]["loaded"], true);
        assert_eq!(
            call(&mut session, empty.clone())["error"]["code"],
            "no_lightmap"
        );
        let frame = call(&mut session, capture.clone());
        assert_eq!(frame["result"]["report"]["paths"], 6, "{frame}");
        assert_eq!(frame["result"]["mean_rgba"], json!([2.0, 1.0, 0.5, 1.0]));
        assert_eq!(frame["result"]["format"], "stats");
        let info = call(&mut session, describe.clone());
        assert!(info["result"]["lightmap_sources"].is_array());
        assert_eq!(
            info["result"]["lightmap_sources"],
            frame["result"]["sources"]
        );
        for rejected in [
            json!({"op":"set_materials","materials":[{"object":1,"xml":"bad"}]}),
            json!({"op":"load","scene":{"meshes":[{}]}}),
            json!({"op":"lightmap","size":[3,3],"job":{"settings":{"vertical_fov":180}}}),
            json!({"op":"relight","mix":{"unknown_field":true}}),
            json!({"op":"clear","wrong":1}),
        ] {
            let reply = call(&mut session, rejected);
            assert!(reply.get("error").is_some(), "{reply}");
            assert_eq!(call(&mut session, empty.clone()), frame);
        }
        let other = call(
            &mut session,
            json!({"op":"render","size":[1,1],"samples":1,"format":"stats"}),
        );
        assert_eq!(other["result"]["report"]["paths"], 1);
        assert_eq!(call(&mut session, empty.clone()), frame);
        let reply = call(&mut session, reset);
        assert!(reply.get("result").is_some(), "{reply}");
        assert_eq!(
            call(&mut session, empty.clone())["error"]["code"],
            "no_lightmap"
        );
        assert!(call(&mut session, describe.clone())["result"]["lightmap_sources"].is_null());
    }
}

#[test]
fn lightmap_commands_require_typed_records_and_bounded_work() {
    let mut session = Session::default();
    let info = call(&mut session, json!({"op":"describe"}));
    let operations = info["result"]["operations"].as_array().unwrap();
    for op in ["bake", "lightmap", "relight"] {
        assert!(operations.iter().any(|name| name == op));
    }
    let pixels = info["result"]["limits"]["lightmap_pixels"]
        .as_u64()
        .unwrap();
    assert!(pixels >= 1920 * 1080);
    let hd = json!({"op":"lightmap","size":[1920,1080],"samples":1,"job":{"passes":true}});
    assert_eq!(call(&mut session, hd)["error"]["code"], "no_scene");
    for bad in [
        json!({"op":"bake"}),
        json!({"op":"bake","settings":[]}),
        json!({"op":"bake","settings":{"widht":12}}),
        json!({"op":"bake","settings":{"width":0}}),
        json!({"op":"bake","settings":{},"format":"png"}),
        json!({"op":"lightmap","job":{"settings":[]}}),
        json!({"op":"lightmap","format":"png"}),
        json!({"op":"relight","mix":[]}),
        json!({"op":"relight","format":"png"}),
        json!({"op":"relight","samples":1}),
    ] {
        assert_eq!(
            call(&mut session, bad.clone())["error"]["code"],
            "invalid_request",
            "{bad}"
        );
    }
    for bad in [
        json!({"op":"bake","settings":{"width":u32::MAX,"height":u32::MAX,"samples":u32::MAX}}),
        json!({"op":"bake","settings":{"width":2048,"height":2048,"samples":65}}),
        json!({"op":"lightmap","size":[1920,1080],"samples":4096}),
        json!({"op":"lightmap","size":[2048,2048],"samples":1}),
    ] {
        assert_eq!(
            call(&mut session, bad.clone())["error"]["code"],
            "limit_exceeded",
            "{bad}"
        );
    }
}

#[test]
fn changing_light_values_adjusts_the_capture_without_new_rays() {
    use glam::{Vec2, Vec3};
    use pentimento_renderer::{LightSample, Lighting};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Sky(Arc<AtomicUsize>);
    impl Lighting for Sky {
        fn light_count(&self) -> usize {
            0
        }
        fn sample(&self, _: usize, _: Vec3, _: Vec2) -> Option<LightSample> {
            None
        }
        fn environment(&self, _: Vec3, _: bool, _: Vec2) -> Vec3 {
            self.0.fetch_add(1, Ordering::Relaxed);
            Vec3::new(2., 1., 0.5)
        }
        fn through_medium(&self, _: Vec3, _: f32) -> (Vec3, Vec3) {
            (Vec3::ONE, Vec3::ZERO)
        }
        fn unit(&self) -> f32 {
            1.
        }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let renderer = Renderer::new(Scene::default(), Sky(calls.clone())).unwrap();
    let mut session = Session::from_renderer(renderer, Job::default());
    let before = calls.load(Ordering::Relaxed);
    let frame = call(
        &mut session,
        json!({"op":"lightmap","size":[4,3],"samples":1,"format":"exr"}),
    );
    assert_exr(&frame);
    let after = calls.load(Ordering::Relaxed);
    assert!(after > before);
    let mix = json!({"sources":{"environment":[2,1,0.5]}});
    let adjusted = call(&mut session, json!({"op":"relight","mix":mix}));
    assert_eq!(
        adjusted["result"]["mean_rgba"],
        json!([4.0, 1.0, 0.25, 1.0]),
        "{adjusted}"
    );
    let file = call(
        &mut session,
        json!({"op":"relight","mix":mix,"format":"exr"}),
    );
    assert_exr(&file);
    let neutral = call(&mut session, json!({"op":"relight"}));
    assert_eq!(neutral["result"]["mean_rgba"], json!([2.0, 1.0, 0.5, 1.0]));
    assert_eq!(calls.load(Ordering::Relaxed), after);
}

#[test]
fn receiver_gains_are_relative_to_the_capture_and_unknown_ids_fail() {
    let mut session = Session::default();
    let scene = json!({
        "materials":[{"dielectric_f0":[0,0,0]}],
        "meshes":[{"id":7,"positions":[[-10,-10,0],[10,-10,0],[0,10,0]],"indices":[0,1,2]}]
    });
    let lights = json!({"environment":[0,0,0],"sources":[
        {"kind":"directional","direction":[0,0,1],"color":[1,0.5,0.25],"intensity":2}
    ]});
    let loaded = call(
        &mut session,
        json!({"op":"load","scene":scene,"lights":lights}),
    );
    assert_eq!(loaded["result"]["loaded"], true, "{loaded}");
    let capture = call(
        &mut session,
        json!({"op":"lightmap","size":[4,4],"samples":2,
        "job":{"settings":{"eye":[0,0,2],"bounces":0}}}),
    );
    let mix = json!({"sources":{"lamp_0":[1,1,1]},"objects":{"7":{"lamp_0":[2,2,2]}}});
    let adjusted = call(&mut session, json!({"op":"relight","mix":mix}));
    let mean = |reply: &Value| {
        serde_json::from_value::<[f32; 4]>(reply["result"]["mean_rgba"].clone())
            .unwrap_or_else(|_| panic!("Expected a successful measurement, got {reply}"))
    };
    let [r, g, b, a] = mean(&capture);
    assert!(r > 0. && g > 0. && b > 0.);
    for (actual, expected) in mean(&adjusted).into_iter().zip([2. * r, 2. * g, 2. * b, a]) {
        assert!((actual - expected).abs() < 1e-5, "{adjusted}");
    }
    let missing = call(
        &mut session,
        json!({"op":"relight","mix":{"objects":{"8":{"lamp_0":[2,2,2]}}}}),
    );
    assert_eq!(missing["error"]["code"], "invalid_request", "{missing}");
    assert_eq!(call(&mut session, json!({"op":"relight"})), capture);
}

fn chunk(session: &mut Session, handle: u64, offset: u64, length: u64) -> Value {
    call(
        session,
        json!({"op":"read_chunk","handle":handle,"offset":offset,"length":length}),
    )
}

#[test]
fn chunked_maps_reassemble_to_valid_exr_and_release_without_losing_the_raw_frame() {
    use exr::prelude::{ReadChannels, ReadLayers, read};

    let mut session = Session::default();
    let scene = json!({"materials":[{}],"meshes":[{
        "id":7,"positions":[[-1,-1,0],[1,-1,0],[0,1,0]],"indices":[0,1,2],
        "uvs":[[0,0],[1,0],[0.5,1]]
    }]});
    assert_eq!(
        call(&mut session, json!({"op":"load","scene":scene}))["result"]["loaded"],
        true
    );
    let mut previous = None;
    for command in [
        json!({"op":"lightmap","size":[4,3],"samples":1,"format":"exr_chunks"}),
        json!({"op":"relight","mix":{"exposure_stops":1},"format":"exr_chunks"}),
        json!({"op":"render","size":[4,3],"job":{"passes":true},"samples":1,"format":"exr_chunks"}),
        json!({"op":"bake","settings":{"object":7,"width":4,"height":3,"samples":1},"format":"exr_chunks"}),
    ] {
        let reply = call(&mut session, command);
        let result = &reply["result"];
        assert_eq!(result["format"], "exr_chunks", "{reply}");
        assert!(result.get("data_base64").is_none());
        let handle = result["handle"].as_u64().unwrap();
        let total = result["byte_length"].as_u64().unwrap();
        if let Some(old) = previous.replace(handle) {
            assert_eq!(
                chunk(&mut session, old, 0, 1)["error"]["code"],
                "invalid_handle"
            );
            let stale = call(&mut session, json!({"op":"release","handle":old}));
            assert_eq!(stale["error"]["code"], "invalid_handle");
        }
        // A read may start anywhere and the last read stops at EOF.
        let last = chunk(&mut session, handle, total - 1, 1 << 20);
        assert_eq!(last["result"]["length"], 1);
        let mut bytes = Vec::new();
        while (bytes.len() as u64) < total {
            let offset = bytes.len() as u64;
            let reply = chunk(&mut session, handle, offset, 127);
            let result = &reply["result"];
            assert_eq!(result["handle"], handle);
            assert_eq!(result["offset"], offset);
            let data = BASE64_STANDARD
                .decode(result["data_base64"].as_str().unwrap())
                .unwrap();
            assert_eq!(data.len() as u64, 127.min(total - offset));
            assert_eq!(result["length"], data.len());
            bytes.extend(data);
        }
        assert_eq!(total, bytes.len() as u64);
        assert_eq!(
            last["result"]["data_base64"],
            BASE64_STANDARD.encode(&bytes[bytes.len() - 1..])
        );
        let layer = read()
            .no_deep_data()
            .largest_resolution_level()
            .all_channels()
            .first_valid_layer()
            .all_attributes()
            .from_buffered(Cursor::new(bytes))
            .unwrap()
            .layer_data;
        assert_eq!((layer.size.width(), layer.size.height()), (4, 3));
    }
    let handle = previous.unwrap();
    let release = json!({"op":"release","handle":handle});
    assert_eq!(
        call(&mut session, release.clone())["result"]["released"],
        true
    );
    assert_eq!(
        call(&mut session, release)["error"]["code"],
        "invalid_handle"
    );
    assert_eq!(
        chunk(&mut session, handle, 0, 4)["error"]["code"],
        "invalid_handle"
    );
    assert_eq!(
        call(&mut session, json!({"op":"relight"}))["result"]["report"]["size"],
        json!([4, 3])
    );
}

#[test]
fn chunk_limits_and_scene_changes_preserve_or_invalidate_exactly_one_handle() {
    let mut session = Session::default();
    let info = call(&mut session, json!({"op":"describe"}));
    assert_eq!(
        info["result"]["map_formats"],
        json!(["exr", "stats", "exr_chunks"])
    );
    assert_eq!(
        info["result"]["formats"],
        json!(["png", "exr", "stats", "preview", "rgba32f", "exr_chunks"])
    );
    let limits = &info["result"]["limits"];
    assert_eq!(limits["image_bytes"], 96 * 1024 * 1024);
    assert_eq!(limits["export_bytes"], 1024 * 1024 * 1024);
    assert_eq!(limits["chunk_bytes"], 1024 * 1024);
    let load = json!({"op":"load","scene":{}});
    let capture = json!({"op":"lightmap","size":[2,2],"samples":1,"format":"exr_chunks"});
    let mut old = None;
    for reset in [
        json!({"op":"clear"}),
        load.clone(),
        json!({"op":"set_materials","materials":[]}),
    ] {
        assert_eq!(call(&mut session, load.clone())["result"]["loaded"], true);
        let reply = call(&mut session, capture.clone());
        let handle = reply["result"]["handle"].as_u64().unwrap();
        let length = reply["result"]["byte_length"].as_u64().unwrap();
        if let Some(previous) = old.replace(handle) {
            assert_eq!(
                chunk(&mut session, previous, 0, 4)["error"]["code"],
                "invalid_handle"
            );
        }
        assert_eq!(
            chunk(&mut session, handle, 0, 0)["error"]["code"],
            "invalid_request"
        );
        assert_eq!(
            chunk(&mut session, handle, length, 1)["error"]["code"],
            "invalid_request"
        );
        assert_eq!(
            chunk(&mut session, handle, u64::MAX, 1)["error"]["code"],
            "invalid_request"
        );
        assert_eq!(
            chunk(&mut session, handle, 0, 1048577)["error"]["code"],
            "limit_exceeded"
        );
        for rejected in [
            json!({"op":"release","handle":handle,"path":"bad"}),
            json!({"op":"read_chunk","handle":handle,"offset":0}),
            json!({"op":"render","format":"exr_chunks","samples":0}),
            json!({"op":"relight","format":"exr_chunks","mix":{"sources":{"unknown":[1,1,1]}}}),
            json!({"op":"lightmap","format":"exr_chunks","samples":0}),
            json!({"op":"load","scene":{"meshes":[{}]}}),
            json!({"op":"set_materials","materials":[{"object":1,"xml":"bad"}]}),
        ] {
            assert!(call(&mut session, rejected).get("error").is_some());
        }
        assert_exr(&call(&mut session, json!({"op":"relight","format":"exr"})));
        assert_eq!(
            chunk(&mut session, handle, 0, 4)["result"]["data_base64"],
            BASE64_STANDARD.encode([0x76, 0x2f, 0x31, 0x01])
        );
        assert!(call(&mut session, reset).get("result").is_some());
        assert_eq!(
            chunk(&mut session, handle, 0, 4)["error"]["code"],
            "invalid_handle"
        );
    }
}

#[test]
fn atlas_pages_bakes_and_failed_replacement_share_one_geometry_revision() {
    let mut session = Session::default();
    let square = |id: u64, x: f32| {
        json!({"id":id,
        "positions":[[x,0,0],[x+1.,0,0],[x+1.,1,0],[x,1,0]],
        "indices":[0,1,2,0,2,3]})
    };
    let scene =
        json!({"op":"load","scene":{"materials":[{}],"meshes":[square(50,0.),square(7,2.)]}});
    let pack = json!({"op":"atlas","settings":{"width":64,"height":32,"padding":2}});
    assert_eq!(
        call(&mut session, pack.clone())["error"]["code"],
        "no_scene"
    );
    assert_eq!(call(&mut session, scene.clone())["result"]["loaded"], true);
    let layout = call(&mut session, pack.clone());
    let id = layout["result"]["atlas_id"].as_u64().unwrap();
    let objs = layout["result"]["objects"].as_array().unwrap();
    assert_eq!(objs.len(), 2);
    assert_eq!(objs[0]["object"], 7);
    assert_eq!(objs[0]["generated"], true);
    let page = |offset, count| json!({"op":"atlas_uvs","atlas_id":id,"object":7,"offset":offset,"count":count});
    let both = call(&mut session, page(0, 10));
    assert_eq!(both["result"]["count"], 2);
    let last = call(&mut session, page(1, 1));
    let uv = both["result"]["uvs"].as_array().unwrap();
    assert_eq!(uv.len(), 6);
    assert_eq!(
        &uv[3..],
        last["result"]["uvs"].as_array().unwrap().as_slice()
    );
    for bad in [
        page(2, 1),
        page(0, 0),
        page(0, 4097),
        json!({"op":"atlas","settings":{"objects":[7,7]}}),
        json!({"op":"atlas","settings":{"objects":[1000]}}),
        json!({"op":"atlas","settings":{"mode":"preserve"}}),
        json!({"op":"bake_atlas","atlas_id":id,"samples":0}),
        json!({"op":"bake_atlas","atlas_id":id,"width":64}),
    ] {
        assert!(call(&mut session, bad).get("error").is_some());
    }
    assert!(
        call(&mut session, json!({"op":"set_materials","materials":[]}))
            .get("error")
            .is_none()
    );
    let bake =
        json!({"op":"bake_atlas","atlas_id":id,"samples":1,"bounces":0,"output_space":"acescg"});
    let stats = call(&mut session, bake.clone());
    assert_eq!(
        stats["result"]["report"]["size"],
        json!([64, 32]),
        "{stats}"
    );
    assert!(stats["result"]["report"]["paths"].as_u64().unwrap() > 0);
    assert_eq!(stats["result"]["directional"], false);
    let mut export = bake.clone();
    export["directional"] = json!(true);
    export["ao_distance"] = json!(4.0);
    export["light_groups"] = json!({"sky":["environment"]});
    export["per_light"] = json!(true);
    export["format"] = json!("exr");
    let image = call(&mut session, export.clone());
    assert!(
        image["result"]["light_groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|group| group["name"] == "sky")
    );
    assert_eq!(image["result"]["visibility"], true, "{image}");
    assert_eq!(image["result"]["directional"], true, "{image}");
    assert_exr(&image);
    export["format"] = json!("exr_chunks");
    let file = call(&mut session, export);
    assert!(file["result"]["byte_length"].as_u64().unwrap() > 0);
    assert_eq!(
        call(&mut session, json!({"op":"describe"}))["result"]["atlas_id"],
        id
    );
    assert_eq!(call(&mut session, scene)["result"]["loaded"], true);
    assert_eq!(
        call(&mut session, page(0, 1))["error"]["code"],
        "invalid_handle"
    );
    let next = call(&mut session, pack);
    assert!(next["result"]["atlas_id"].as_u64().unwrap() > id);
    assert_eq!(call(&mut session, bake)["error"]["code"], "invalid_handle");
}

#[test]
fn preview_and_external_processing_retain_original_linear_pixels() {
    let mut session = Session::default();
    let preview = json!({"op":"render","size":[2,2],"samples":1,"format":"preview","job":{"output_space":"acescg"}});
    assert_eq!(
        call(&mut session, preview.clone())["error"]["code"],
        "invalid_request"
    );
    let cube: Vec<_> = [0.25_f32, 0.5, 0.75]
        .repeat(125)
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    let mut install = json!({"op":"set_display","size":5,"name":"constant","exposure_stops":1,"data_base64":BASE64_STANDARD.encode(&cube)});
    assert_eq!(call(&mut session, install.clone())["result"]["size"], 5);
    for bad in [vec![], vec![0xff; cube.len()], cube[1..].to_vec()] {
        install["name"] = json!("bad");
        install["data_base64"] = json!(BASE64_STANDARD.encode(&bad));
        assert_eq!(
            call(&mut session, install.clone())["error"]["code"],
            "invalid_request"
        );
    }
    call(
        &mut session,
        json!({"op":"load","scene":{},"working_space":"acescg"}),
    );
    assert_eq!(
        call(&mut session, json!({"op":"describe"}))["result"]["display"]["name"],
        "constant"
    );
    let result = call(&mut session, preview.clone());
    let png = BASE64_STANDARD
        .decode(result["result"]["data_base64"].as_str().unwrap())
        .unwrap();
    let mut decoder = png::Decoder::new(Cursor::new(&png)).read_info().unwrap();
    let mut rgba = [0u8; 16];
    decoder.next_frame(&mut rgba).unwrap();
    assert_eq!(rgba.as_slice(), [64, 128, 191, 255].repeat(4));
    let mut command = preview;
    command["format"] = json!("rgba32f");
    let raw = call(&mut session, command.clone());
    let read = |session: &mut Session, value: &Value| {
        assert_eq!(value["result"]["byte_length"], 64);
        let handle = value["result"]["handle"].as_u64().unwrap();
        let data = chunk(session, handle, 0, 64);
        BASE64_STANDARD
            .decode(data["result"]["data_base64"].as_str().unwrap())
            .unwrap()
    };
    let before = read(&mut session, &raw);
    assert_eq!(&before[12..16], &1f32.to_le_bytes());
    command["op"] = json!("lightmap");
    command["format"] = json!("stats");
    assert!(call(&mut session, command).get("result").is_some());
    let view = call(&mut session, json!({"op":"view","format":"preview"}));
    assert_eq!(
        view["result"]["data_base64"],
        result["result"]["data_base64"]
    );
    let after = call(&mut session, json!({"op":"view","format":"rgba32f"}));
    assert_eq!(read(&mut session, &after), before);
    call(&mut session, json!({"op":"clear"}));
    assert!(call(&mut session, json!({"op":"describe"}))["result"]["display"].is_null());
}

#[test]
fn object_property_bindings_are_typed_and_transactional() {
    let mut session = Session::default();
    let xml = r#"<materialx version="1.39">
      <geompropvalue name="tint" type="color3">
        <input name="geomprop" type="string" value="finish"/>
      </geompropvalue>
      <surface_unlit name="shader" type="surfaceshader">
        <input name="emission_color" type="color3" nodename="tint"/>
      </surface_unlit>
      <surfacematerial name="paint" type="material">
        <input name="surfaceshader" type="surfaceshader" nodename="shader"/>
      </surfacematerial>
    </materialx>"#;
    let mut binding = json!({"object":7,"xml":xml,"properties":{"finish":{"type":"color3","value":[0.25,0.5,2]}}});
    let load = json!({"op":"load","scene":{"materials":[{}],"meshes":[{"id":7,
        "positions":[[-5,-5,0],[5,-5,0],[0,5,0]],"indices":[0,1,2]}]},"materials":[binding]});
    let result = call(&mut session, load);
    assert_eq!(result["result"]["loaded"], true, "{result}");
    binding["properties"]["finish"]["type"] = json!("vector3");
    let invalid = call(
        &mut session,
        json!({"op":"set_materials","materials":[binding]}),
    );
    assert_eq!(invalid["error"]["code"], "invalid_material");
    let render = json!({"op":"render","size":[1,1],"samples":1,"format":"stats","job":{"settings":{"eye":[0,0,1],"bounces":0}}});
    let pixels = call(&mut session, render);
    assert_eq!(
        pixels["result"]["mean_rgba"],
        json!([0.25, 0.5, 2.0, 1.0]),
        "{pixels}"
    );
}

#[test]
fn resident_command_never_substitutes_a_cpu_job() {
    let mut session = Session::default();
    call(&mut session, json!({"op":"load","scene":{}}));
    let mut render = json!({"op":"render_diffuse_gpu","job":{"device":"cpu"},"size":[1,1],"format":"stats","samples":1});
    let failed = call(&mut session, render.clone());
    assert_eq!(failed["error"]["code"], "render_failed");
    assert!(
        failed["error"]["message"]
            .as_str()
            .unwrap()
            .contains("device gpu")
    );
    if !pentimento_renderer::GPU_ENABLED {
        render.as_object_mut().unwrap().remove("job");
        let disabled = call(&mut session, render);
        assert!(
            disabled["error"]["message"]
                .as_str()
                .unwrap()
                .contains("disabled")
        );
    }
}

#[test]
#[ignore = "requires physical GPU"]
#[cfg(feature = "gpu")]
fn resident_worker_matches_the_lambertian_integral() {
    let mut session = Session::default();
    let scene = json!({"meshes":[{"id":7,"positions":[[-5,-5,0],[5,-5,0],[0,5,0]],"indices":[0,1,2]}],
        "materials":[{"base_color":[0.5,0.25,0.75,1],"dielectric_f0":[0,0,0]}]});
    let lights = json!({"environment":[0.5,0.25,0.75],"sources":[{"kind":"directional","direction":[0,0,1],"color":[1,0.5,0.25],"intensity":std::f32::consts::PI}]});
    let loaded = call(
        &mut session,
        json!({"op":"load","scene":scene,"lights":lights,"working_space":"rec709"}),
    );
    assert_eq!(loaded["result"]["loaded"], true, "{loaded}");
    let result = call(
        &mut session,
        json!({"op":"render_diffuse_gpu","size":[17,13],"samples":4,"format":"stats","job":{"device":"gpu","settings":{"eye":[0,0,1],"bounces":2}}}),
    );
    for (i, expected) in [0.75, 0.1875, 0.75, 1.0].into_iter().enumerate() {
        let actual = result["result"]["mean_rgba"][i]
            .as_f64()
            .unwrap_or_else(|| panic!("{result}"));
        assert!((actual - expected).abs() < 1e-5, "{result}");
    }
}

#[test]
#[ignore = "requires physical GPU"]
#[cfg(feature = "gpu")]
fn resident_worker_ggx_matches_normal_incidence() {
    let mut session = Session::default();
    let scene = json!({"meshes":[{"id":7,"positions":[[-5,-5,0],[5,-5,0],[0,5,0]],"indices":[0,1,2]}],
        "materials":[{"base_color":[0,0,0,1],"roughness":1,"dielectric_f0":[1,0.5,0.25]}]});
    let lights = json!({"environment":[0,0,0],"sources":[{"kind":"directional","direction":[0,0,1],"color":[1,1,1],"intensity":std::f32::consts::PI}]});
    let loaded = call(
        &mut session,
        json!({"op":"load","scene":scene,"lights":lights,"working_space":"rec709"}),
    );
    assert_eq!(loaded["result"]["loaded"], true, "{loaded}");
    let result = call(
        &mut session,
        json!({"op":"render_ggx_gpu","size":[1,1],"samples":16,"format":"stats","job":{"device":"gpu","settings":{"eye":[0,0,1],"vertical_fov":1,"bounces":0}}}),
    );
    for (i, expected) in [0.25, 0.125, 0.0625, 1.0].into_iter().enumerate() {
        let actual = result["result"]["mean_rgba"][i]
            .as_f64()
            .unwrap_or_else(|| panic!("{result}"));
        assert!((actual - expected).abs() < 1e-4, "{result}");
    }
}

#[test]
fn progressive_handles_survive_previews_and_failed_edits_and_retire_on_finish() {
    let mut session = Session::default();
    let load = json!({"op":"load","scene":{"materials":[{}],"meshes":[{"id":7,"positions":[[-2,-2,0],[2,-2,0],[0,2,0]],"indices":[0,1,2]}]},"working_space":"acescg"});
    call(&mut session, load.clone());
    let mut request = json!({"op":"begin","size":[12,8],"samples":6,"job":{"settings":{"eye":[0,0,2]},"denoise":true,"output_space":"acescg"}});
    let start = call(&mut session, request.clone());
    let id = &start["result"]["job_id"];
    assert_eq!(start["result"]["progress"]["samples"], 0, "{start}");
    let step = json!({"op":"advance","job_id":id,"samples":2,"format":"stats"});
    let preview = call(&mut session, step.clone());
    assert_eq!(preview["result"]["progress"]["paths"], 192, "{preview}");
    assert_eq!(preview["result"]["frame"]["report"]["size"], json!([12, 8]));
    for invalid in [
        json!({"op":"advance","job_id":id,"samples":1,"format":"png"}),
        json!({"op":"finish","job_id":id,"format":"stats"}),
        json!({"op":"begin","size":[0,0]}),
        json!({"op":"advance","job_id":99,"samples":2}),
        json!({"op":"set_materials","materials":[{"object":7,"xml":"invalid"}]}),
    ] {
        assert!(call(&mut session, invalid).get("error").is_some());
        assert_eq!(
            call(&mut session, json!({"op":"describe"}))["result"]["progressive"]["progress"]["samples"],
            2
        );
    }
    request["op"] = json!("render");
    request["format"] = json!("stats");
    let reference = call(&mut session, request);
    assert!(reference.get("result").is_some());
    let end = call(
        &mut session,
        json!({"op":"advance","job_id":id,"samples":10}),
    );
    assert_eq!(end["result"]["progress"]["complete"], true);
    let final_image = call(
        &mut session,
        json!({"op":"finish","job_id":id,"format":"stats"}),
    );
    assert_eq!(final_image, reference);
    assert_eq!(call(&mut session, step)["error"]["code"], "invalid_handle");
    for change in [
        json!({"op":"set_materials","materials":[]}),
        load,
        json!({"op":"cancel"}),
        json!({"op":"clear"}),
    ] {
        let active = call(&mut session, json!({"op":"begin","size":[1,2],"samples":2}));
        let current = &active["result"]["job_id"];
        assert!(current.as_u64().unwrap() > id.as_u64().unwrap());
        let mut change = change;
        if change["op"] == "cancel" {
            change["job_id"] = current.clone();
        }
        assert!(call(&mut session, change).get("result").is_some());
        assert_eq!(
            call(
                &mut session,
                json!({"op":"advance","job_id":current,"samples":1})
            )["error"]["code"],
            "invalid_handle"
        );
    }
}

#[test]
fn mixer_discovers_receivers_and_filters_color_before_srgb_encoding() {
    let mut session = Session::default();
    let list = json!({"op":"receivers"});
    assert_eq!(
        call(&mut session, list.clone())["error"]["code"],
        "no_lightmap"
    );
    let id = 9007199254740993u64;
    let load = json!({"op":"load","working_space":"acescg","scene":{"materials":[{"unlit":true,"base_color":[0.5,0.25,0.125,1.0]}],"meshes":[{"id":id,"name":"Panel","positions":[[-100,-100,0],[100,-100,0],[0,100,0]],"indices":[0,1,2]}]}});
    assert_eq!(call(&mut session, load)["result"]["loaded"], true);
    let frame = call(
        &mut session,
        json!({"op":"lightmap","size":[5,3],"samples":1,"job":{"settings":{"eye":[0,0,2]},"output_space":"acescg"}}),
    );
    let info = call(&mut session, list);
    assert_eq!(
        info["result"]["objects"],
        json!([{"id":id.to_string(),"label":format!("Panel#{id}")}]),
        "{frame}"
    );
    assert_eq!(info["result"]["report"], frame["result"]["report"]);
    let view = json!({"op":"view","format":"png","downsample":2});
    let result = call(&mut session, view.clone());
    assert_eq!(result["result"]["size"], json!([3, 2]));
    let data = BASE64_STANDARD
        .decode(result["result"]["data_base64"].as_str().unwrap())
        .unwrap();
    let mut decoder = png::Decoder::new(Cursor::new(&data)).read_info().unwrap();
    let mut rgba = [0; 24];
    decoder.next_frame(&mut rgba).unwrap();
    for pixel in rgba.as_chunks::<4>().0 {
        for (&actual, expected) in pixel.iter().zip([188, 137, 99, 255]) {
            assert!(actual.abs_diff(expected) <= 1, "{rgba:?}");
        }
    }
    for bad in [
        json!({"op":"view","format":"png","downsample":0}),
        json!({"op":"view","format":"preview","downsample":65}),
        json!({"op":"view","format":"rgba32f","downsample":2}),
        json!({"op":"receivers","offset":2}),
    ] {
        assert_eq!(call(&mut session, bad)["error"]["code"], "invalid_request");
    }
    assert_eq!(call(&mut session, view), result);
}
