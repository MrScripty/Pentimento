use super::super::tests::Folder;
use super::super::textures::tests::png;
use super::*;
use serde_json::json;

/// A square of 2 by 2 m that faces +Z: positions, texture coordinates and indices.
fn square() -> Vec<u8> {
    let mut bytes = Vec::new();
    let corners = [[-1.0f32, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    for [x, y] in corners {
        bytes.extend([x, y, 0.0].iter().flat_map(|v| v.to_le_bytes()));
    }
    for [x, y] in corners {
        let uv = [(x + 1.0) / 2.0, (1.0 - y) / 2.0];
        bytes.extend(uv.iter().flat_map(|v| v.to_le_bytes()));
    }
    bytes.extend([0u16, 1, 2, 0, 2, 3].iter().flat_map(|v| v.to_le_bytes()));
    bytes
}

/// A scene with one square, to be changed by a test.
fn scene() -> Value {
    json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "name": "Square", "mesh": 0 }],
        "meshes": [{ "primitives": [{
            "attributes": { "POSITION": 0, "TEXCOORD_0": 1 },
            "indices": 2,
            "material": 0,
        }] }],
        "materials": [{}],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" },
            { "bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC2" },
            { "bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR" },
        ],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 48 },
            { "buffer": 0, "byteOffset": 48, "byteLength": 32 },
            { "buffer": 0, "byteOffset": 80, "byteLength": 12 },
        ],
        "buffers": [{ "byteLength": 92 }],
    })
}

/// Add data to the binary part and return the number of its view.
fn add(json: &mut Value, binary: &mut Vec<u8>, bytes: &[u8]) -> usize {
    binary.resize(binary.len().next_multiple_of(4), 0);
    let views = json["bufferViews"].as_array_mut().unwrap();
    views.push(json!({ "buffer": 0, "byteOffset": binary.len(), "byteLength": bytes.len() }));
    let view = views.len() - 1;
    binary.extend(bytes);
    json["buffers"][0]["byteLength"] = binary.len().into();
    view
}

fn glb(json: &Value, binary: &[u8]) -> Vec<u8> {
    let mut text = serde_json::to_vec(json).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    let length = 28 + text.len() + binary.len();
    for word in [2, length as u32, text.len() as u32] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(b"JSON");
    bytes.extend(text);
    bytes.extend((binary.len() as u32).to_le_bytes());
    bytes.extend(b"BIN\0");
    bytes.extend(binary);
    bytes
}

/// Read a file as the import does, before anything is placed.
fn draft(bytes: &[u8]) -> Result<Draft<'static>, String> {
    let folder = Folder::new();
    let (source, bytes) = Source::open(&folder.file("model.glb", bytes)).unwrap();
    read(bytes.leak(), &source)
}

fn point(part: &Part, vertex: usize) -> Vec3 {
    part.place
        .transform_point3(part.surface.positions[vertex].into())
}

fn close(a: Vec3, b: Vec3) {
    assert!(a.distance(b) < 1.0e-4, "{a} is not {b}");
}

#[test]
fn a_hierarchy_becomes_objects_at_their_places_in_the_world() {
    let mut json = scene();
    json["nodes"] = json!([
        { "children": [1, 2], "translation": [10, 0, 0], "scale": [2, 2, 2] },
        { "name": "Left", "mesh": 0, "translation": [1, 0, 0] },
        { "name": "Right", "mesh": 0, "matrix": [-1,0,0,0, 0,1,0,0, 0,0,1,0, 0,3,0,1] },
    ]);
    let draft = draft(&glb(&json, &square())).unwrap();
    let names: Vec<_> = draft.parts.iter().map(|p| &p.name[..]).collect();
    assert_eq!(names, ["Left", "Right"]);
    close(point(&draft.parts[0], 0), Vec3::new(10.0, -2.0, 0.0));
    close(point(&draft.parts[1], 0), Vec3::new(12.0, 4.0, 0.0));
    assert!(draft.notes.is_empty());

    // An object's transform cannot mirror, so its vertices do, and it still faces +Z.
    let folder = Folder::new();
    let path = folder.file("model.glb", glb(&json, &square()));
    let model = super::super::read(&path).unwrap();
    let mirrored = &model.objects[1];
    assert!(mirrored.transform.scale.min_element() > 0.0);
    let surface = crate::surface_cache::build(&mirrored.mesh).unwrap();
    let [a, b, c] = surface.face_positions(0);
    assert!((b - a).cross(c - a).z > 0.0);
}

#[test]
fn text_files_read_their_data_from_beside_them_or_within() {
    let folder = Folder::new();
    let mut json = scene();
    folder.file("some data.bin", square());
    json["buffers"][0]["uri"] = "some%20data.bin".into();
    let read = |json: &Value| {
        let path = folder.file("model.gltf", serde_json::to_vec(json).unwrap());
        super::super::read(&path).map(|m| m.triangles)
    };
    assert_eq!(read(&json), Ok(2));
    // Base64 of zeros: all triangles are flat then.
    let zeros = format!("data:application/octet-stream;base64,{}", "A".repeat(124));
    json["buffers"][0]["uri"] = zeros.into();
    assert!(read(&json).unwrap_err().contains("no surfaces"));
    for outside in [
        "../secret.bin",
        "/etc/hostname",
        "file:///etc/hostname",
        "..%2Fx",
    ] {
        json["buffers"][0]["uri"] = outside.into();
        assert!(read(&json).unwrap_err().contains("outside its folder"));
    }
    json["buffers"][0]["uri"] = "gone.bin".into();
    assert!(read(&json).unwrap_err().contains("missing"));
    json["buffers"][0].as_object_mut().unwrap().remove("uri");
    assert!(read(&json).unwrap_err().contains("no binary data"));
}

#[test]
fn materials_keep_their_factors_and_share_their_textures() {
    let (mut json, mut binary) = (scene(), square());
    let image = png(2, 2, |x, _| [255 * x as u8, 40, 200, 255]);
    let view = add(&mut json, &mut binary, &image);
    json["images"] = json!([{ "bufferView": view, "mimeType": "image/png" }]);
    json["textures"] = json!([{ "source": 0 }]);
    json["materials"] = json!([{
        "pbrMetallicRoughness": {
            "baseColorFactor": [0.5, 0.25, 1, 0.5],
            "baseColorTexture": { "index": 0 },
            "metallicFactor": 0.75,
            "roughnessFactor": 0.25,
            "metallicRoughnessTexture": { "index": 0 },
        },
        "occlusionTexture": { "index": 0 },
        "normalTexture": { "index": 0, "scale": 0.5 },
        "emissiveTexture": { "index": 0, "texCoord": 1 },
        "emissiveFactor": [1, 0.5, 0],
        "alphaMode": "MASK",
        "alphaCutoff": 0.3,
        "doubleSided": true,
        "extensions": {
            "KHR_materials_emissive_strength": { "emissiveStrength": 4 },
            "KHR_materials_clearcoat": { "clearcoatFactor": 0.8 },
            "KHR_materials_transmission": {
                "transmissionFactor": 0.7, "transmissionTexture": { "index": 0 }
            },
        },
    }]);
    json["extensionsUsed"] = json!(["KHR_materials_clearcoat", "KHR_materials_transmission"]);
    let draft = draft(&glb(&json, &binary)).unwrap();
    let material = &draft.materials[0];
    let from = &material.standard;
    assert_eq!(from.base_color, Color::linear_rgba(0.5, 0.25, 1.0, 0.5));
    assert_eq!((from.metallic, from.perceptual_roughness), (0.75, 0.25));
    assert_eq!(from.emissive, LinearRgba::rgb(4.0, 2.0, 0.0));
    assert_eq!(from.alpha_mode, AlphaMode::Mask(0.3));
    assert_eq!(
        (from.clearcoat, from.clearcoat_perceptual_roughness),
        (0.8, 0.0)
    );
    assert!(from.double_sided && from.cull_mode.is_none());
    // Occlusion, roughness and metalness come from one image.
    assert_eq!(material.surface, material.occlusion);
    assert_eq!(material.finish.glass, 0.7);
    assert_eq!(material.finish.maps[0], material.surface);
    assert_ne!(material.color, material.surface);
    assert_eq!(material.emissive, None);
    assert_eq!(draft.textures.len(), 3);
    assert!(draft.notes[0].contains("layout of their own"));
}

#[test]
fn invalid_glass_texture_is_rejected_before_decoding() {
    let mut json = scene();
    json["materials"][0]["extensions"] = json!({
        "KHR_materials_transmission": {
            "transmissionFactor": 1., "transmissionTexture": { "index": 42 }
        }
    });
    assert!(draft(&glb(&json, &square())).is_err());
}

#[test]
fn texture_transforms_are_applied_to_the_coordinates() {
    let (mut json, mut binary) = (scene(), square());
    let image = png(1, 1, |_, _| [255; 4]);
    let view = add(&mut json, &mut binary, &image);
    json["images"] = json!([{ "bufferView": view, "mimeType": "image/png" }]);
    json["textures"] = json!([{ "source": 0 }]);
    json["extensionsUsed"] = json!(["KHR_texture_transform"]);
    json["extensionsRequired"] = json!(["KHR_texture_transform"]);
    json["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"] = json!({
        "index": 0,
        "extensions": { "KHR_texture_transform": {
            "offset": [0.5, 0], "scale": [2, 3], "rotation": std::f32::consts::FRAC_PI_2,
        } },
    });
    let draft = draft(&glb(&json, &binary)).unwrap();
    // The specification turns (u, v) into (v, -u) for this angle, after scaling.
    let uv = Vec2::from(draft.parts[0].surface.uvs[1]);
    assert!(uv.distance(Vec2::new(0.5 + 3.0, -2.0)) < 1.0e-5, "{uv}");
}

#[test]
fn quantized_strided_and_sparse_numbers_are_read() {
    let (mut json, mut binary) = (scene(), square());
    // Two bytes per number, padded to eight per vertex, and one corner changed.
    let corners = [[-1i16, -1], [1, -1], [1, 1], [-1, 1]];
    let bytes: Vec<u8> = corners
        .iter()
        .flat_map(|[x, y]| [x * i16::MAX, y * i16::MAX, 0, 77])
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let positions = add(&mut json, &mut binary, &bytes);
    json["bufferViews"][positions]["byteStride"] = 8.into();
    let places = add(&mut json, &mut binary, &[2]);
    let change: Vec<u8> = [i16::MAX, 0, 0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let changes = add(&mut json, &mut binary, &change);
    json["accessors"][0] = json!({
        "bufferView": positions, "componentType": 5122, "normalized": true,
        "count": 4, "type": "VEC3",
        "sparse": {
            "count": 1,
            "indices": { "bufferView": places, "componentType": 5121 },
            "values": { "bufferView": changes },
        },
    });
    json["extensionsRequired"] = json!(["KHR_mesh_quantization"]);
    json["extensionsUsed"] = json!(["KHR_mesh_quantization"]);
    let draft = draft(&glb(&json, &binary)).unwrap();
    let positions = &draft.parts[0].surface.positions;
    assert_eq!(positions[1], [1.0, -1.0, 0.0]);
    assert_eq!(positions[2], [1.0, 0.0, 0.0]);
}

#[test]
fn strips_and_fans_keep_their_front() {
    for mode in [5, 6] {
        let mut json = scene();
        json["meshes"][0]["primitives"][0]["mode"] = mode.into();
        json["accessors"][2]["count"] = 4.into();
        let mut binary = square();
        let order: [u16; 4] = if mode == 5 {
            [0, 1, 3, 2]
        } else {
            [0, 1, 2, 3]
        };
        for (i, v) in order.iter().enumerate() {
            binary[80 + i * 2..][..2].copy_from_slice(&v.to_le_bytes());
        }
        let draft = draft(&glb(&json, &binary)).unwrap();
        let surface = &draft.parts[0].surface;
        assert_eq!(surface.triangles.len(), 2);
        for t in &surface.triangles {
            let [a, b, c] = t.map(|v| Vec3::from(surface.positions[v as usize]));
            assert!((b - a).cross(c - a).z > 0.0, "mode {mode}");
        }
    }
}

#[test]
fn a_skinned_mesh_takes_the_pose_of_the_file() {
    let (mut json, mut binary) = (scene(), square());
    let joints = add(&mut json, &mut binary, &[1, 0, 0, 0].repeat(4));
    let weights: Vec<u8> = [1.0f32, 0.0, 0.0, 0.0]
        .repeat(4)
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let weights = add(&mut json, &mut binary, &weights);
    let accessors = json["accessors"].as_array_mut().unwrap();
    accessors
        .push(json!({ "bufferView": joints, "componentType": 5121, "count": 4, "type": "VEC4" }));
    accessors
        .push(json!({ "bufferView": weights, "componentType": 5126, "count": 4, "type": "VEC4" }));
    let attributes = &mut json["meshes"][0]["primitives"][0]["attributes"];
    attributes["JOINTS_0"] = 3.into();
    attributes["WEIGHTS_0"] = 4.into();
    json["skins"] = json!([{ "joints": [1, 2] }]);
    json["nodes"] = json!([
        // The place of the node itself does not matter.
        { "mesh": 0, "skin": 0, "translation": [100, 0, 0] },
        { "children": [2] },
        { "translation": [0, 5, 0] },
    ]);
    json["scenes"][0]["nodes"] = json!([0, 1]);
    let made = draft(&glb(&json, &binary)).unwrap();
    close(point(&made.parts[0], 2), Vec3::new(1.0, 6.0, 0.0));
    // A joint that does not exist.
    json["skins"][0]["joints"] = json!([1]);
    assert!(draft(&glb(&json, &binary)).is_err());
}

#[test]
fn damaged_files_are_refused() {
    let good = glb(&scene(), &square());
    assert!(draft(&good).is_ok());
    for end in [0, 3, 11, 19, 60, good.len() - 1] {
        assert!(draft(&good[..end]).is_err(), "cut at {end}");
    }
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 14] = [
        ("vertices", |j| j["accessors"][0]["count"] = 5.into()),
        ("numbers", |j| {
            j["accessors"][0]["count"] = 4_000_000_000u64.into()
        }),
        ("indices", |j| j["accessors"][2]["count"] = 7.into()),
        ("offset", |j| {
            j["bufferViews"][0]["byteOffset"] = u64::MAX.into()
        }),
        ("length", |j| {
            j["bufferViews"][0]["byteLength"] = u64::MAX.into()
        }),
        ("view", |j| j["accessors"][0]["bufferView"] = 9.into()),
        ("accessor", |j| {
            j["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = 9.into();
        }),
        ("no positions", |j| {
            j["meshes"][0]["primitives"][0]["attributes"] = json!({ "TEXCOORD_0": 1 });
        }),
        ("shape", |j| j["accessors"][0]["type"] = "VEC2".into()),
        ("kind", |j| j["accessors"][2]["componentType"] = 5126.into()),
        ("buffer", |j| j["buffers"][0]["byteLength"] = 1000.into()),
        ("mesh", |j| j["nodes"][0]["mesh"] = 3.into()),
        ("version", |j| j["asset"]["version"] = "1.0".into()),
        ("compressed", |j| {
            j["extensionsRequired"] = json!(["KHR_draco_mesh_compression"]);
        }),
    ];
    for (name, change) in changes {
        let mut json = scene();
        change(&mut json);
        assert!(draft(&glb(&json, &square())).is_err(), "{name}");
    }
}

#[test]
fn a_node_that_contains_itself_is_read_once() {
    let mut json = scene();
    json["nodes"][0]["children"] = json!([0]);
    assert_eq!(draft(&glb(&json, &square())).unwrap().parts.len(), 1);
}

#[test]
fn independent_index_ranges_but_memory_for_every_placed_mesh() {
    // Exercise the estimate alone. No allocation of the declared large arrays.
    let mut json = scene();
    let count = u32::MAX as usize / 600_000 + 1;
    json["nodes"] = vec![json!({ "mesh": 0 }); count].into();
    json["scenes"][0]["nodes"] = (0..count).collect();
    json["accessors"][2]["count"] = 600_000.into();
    let estimate = |json: &Value| {
        let doc = parse(&serde_json::to_vec(json).unwrap()).unwrap();
        placed_bytes(&doc, &places(&doc))
    };
    assert_eq!(
        estimate(&json),
        Ok(count as u64 * super::super::geometry_bytes(4, 200_000))
    );
    // The same count of corners in a single triangle strip cannot be
    // expanded to one 32-bit triangle list.
    json["meshes"][0]["primitives"][0]["mode"] = 5.into();
    json["accessors"][2]["count"] = (u32::MAX / 3 + 3).into();
    assert!(estimate(&json).unwrap_err().contains("32-bit"));
}

#[test]
fn normalized_vertex_colors_survive_normal_generation_and_export() {
    let mut json = scene();
    let mut binary = square();
    let rgba = [
        255, 0, 0, 255, 0, 255, 0, 127, 0, 0, 255, 255, 255, 255, 255, 0,
    ];
    let view = add(&mut json, &mut binary, &rgba);
    json["accessors"].as_array_mut().unwrap().push(
        json!({"bufferView":view,"componentType":5121,"normalized":true,"count":4,"type":"VEC4"}),
    );
    json["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = json!(3);
    let mut world = bevy::prelude::World::new();
    world.init_resource::<bevy::prelude::Assets<bevy::prelude::Mesh>>();
    world.init_resource::<bevy::prelude::Assets<bevy::prelude::Image>>();
    world.init_resource::<bevy::prelude::Assets<bevy::prelude::StandardMaterial>>();
    crate::import_model_bytes(&mut world, "square.glb", &glb(&json, &binary)).unwrap();
    let bytes = crate::glb_bytes(&mut world).unwrap();
    let read = draft(&bytes).unwrap();
    let surface = &read.parts[0].surface;
    assert_eq!(surface.colors.len(), 4);
    for (position, color) in surface.positions.iter().zip(&surface.colors) {
        let index = match (position[0] > 0., position[1] > 0.) {
            (false, false) => 0,
            (true, false) => 1,
            (true, true) => 2,
            (false, true) => 3,
        };
        assert_eq!(
            color.map(|v| (v * 255.).round() as u8),
            rgba[index * 4..index * 4 + 4]
        );
    }
}
