#![cfg(not(target_arch = "wasm32"))]
use base64::{Engine as _, prelude::BASE64_STANDARD};
use pentimento_renderer::agent::Session;
use serde_json::{Value, json};

fn send(s: &mut Session, command: Value) -> Value {
    let request = json!({"version":1,"request_id":"upload","command":command});
    serde_json::from_str(&s.request_json(&request.to_string())).unwrap()
}

fn chunk(s: &mut Session, id: u64, offset: usize, bytes: &[u8]) -> Value {
    send(
        s,
        json!({"op":"upload_chunk","upload_id":id,"offset":offset,"data_base64":BASE64_STANDARD.encode(bytes)}),
    )
}

#[test]
fn partial_buffers_and_failed_loads_do_not_expire_the_previous_scene() {
    let mut s = Session::default();
    send(&mut s, json!({"op":"load","scene":{}}));
    let begin = json!({"op":"begin_upload","byte_length":4});
    let first = send(&mut s, begin.clone())["result"]["upload_id"]
        .as_u64()
        .unwrap();
    let load = json!({"op":"load","scene":{},"buffers":[{"target":"texture","upload_id":first,"size":[1,1],"format":"rgba8"}]});
    assert_eq!(
        chunk(&mut s, first, 0, &[1, 2])["result"]["complete"],
        false
    );
    assert_eq!(
        chunk(&mut s, first, 1, &[3, 4])["error"]["code"],
        "invalid_request"
    );
    assert_eq!(
        chunk(&mut s, first, 2, &[3, 4, 5])["error"]["code"],
        "invalid_request"
    );
    assert_eq!(
        send(&mut s, load.clone())["error"]["code"],
        "invalid_request"
    );
    assert_eq!(
        send(&mut s, json!({"op":"describe"}))["result"]["loaded"],
        true
    );
    assert_eq!(chunk(&mut s, first, 2, &[3, 4])["result"]["complete"], true);
    let mut invalid = load.clone();
    invalid["buffers"][0]["format"] = json!("rgba32f");
    assert_eq!(send(&mut s, invalid)["error"]["code"], "invalid_request");
    assert_eq!(send(&mut s, load.clone())["result"]["loaded"], true);
    assert_eq!(send(&mut s, load)["error"]["code"], "invalid_handle");
    let next = send(&mut s, begin.clone())["result"]["upload_id"]
        .as_u64()
        .unwrap();
    assert!(next > first);
    send(&mut s, json!({"op":"clear"}));
    assert_eq!(
        chunk(&mut s, next, 0, &[1])["error"]["code"],
        "invalid_handle"
    );
    let latest = send(&mut s, begin)["result"]["upload_id"].as_u64().unwrap();
    assert!(latest > next);
    let discard = json!({"op":"discard_upload","upload_id":latest});
    assert_eq!(send(&mut s, discard.clone())["result"]["discarded"], latest);
    assert_eq!(send(&mut s, discard)["error"]["code"], "invalid_handle");
    assert_eq!(
        send(&mut s, json!({"op":"begin_upload","byte_length":536870916}))["error"]["code"],
        "limit_exceeded"
    );
}

#[test]
fn managed_wide_gamut_upload_converts_before_filtering_and_preserves_float_sign() {
    let mut s = Session::default();
    let bytes = [-0.125f32, 0.25, 4., 1.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    let id = send(&mut s, json!({"op":"begin_upload","byte_length":16}))["result"]["upload_id"]
        .as_u64()
        .unwrap();
    assert_eq!(chunk(&mut s, id, 0, &bytes)["result"]["complete"], true);
    let scene = json!({"materials":[{"base_texture":0,"unlit":true}],
        "meshes":[{"id":1,"positions":[[-5,-5,0],[5,-5,0],[0,5,0]],"uvs":[[0,0],[1,0],[0.5,1]],"indices":[0,1,2]}]});
    let loaded = send(
        &mut s,
        json!({"op":"load","working_space":"acescg","scene":scene,"buffers":[{"target":"texture","upload_id":id,"size":[1,1],"format":"rgba32f","source_space":"aces2065-1"}]}),
    );
    assert_eq!(loaded["result"]["loaded"], true, "{loaded}");
    let result = send(
        &mut s,
        json!({"op":"render","size":[1,1],"samples":1,"job":{"settings":{"eye":[0,0,1]},"output_space":"aces2065-1"},"format":"stats"}),
    );
    for (i, v) in [-0.125, 0.25, 4., 1.].into_iter().enumerate() {
        let actual = result["result"]["mean_rgba"][i].as_f64().unwrap();
        assert!((v - actual).abs() < 5e-6, "{result}");
    }
}
