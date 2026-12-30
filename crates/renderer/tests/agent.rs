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
