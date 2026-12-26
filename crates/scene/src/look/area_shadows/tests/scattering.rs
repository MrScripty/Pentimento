//! Light below surfaces in the whole editor: beside its lamps, its water, its paint and
//! in saved pictures. `look/scattering/tests.rs` compares the light itself with theory.
//!
//! `PENTIMENTO_SHADOW_PICTURES` keeps the pictures.

use super::editor::look;
use super::patterns::mean;
use super::*;
use crate::surface_shading::dressed;
use painting::shading::{ORDINARY, Property, Shades};
use pentimento_ipc::{
    LookCommand, Medium, MediumKind, SceneLightInfo, Surroundings, SurroundingsKind, ToneMapping,
};

/// Skin without reflections, with the reach of red, green and blue in metres.
fn skin(reach: [f32; 3], glow: f32) -> Shades {
    let mut shades = chalk();
    shades[Property::Scatter as usize] = 1.0;
    for (property, reach) in Property::REACH.into_iter().zip(reach) {
        shades[property as usize] = reach;
    }
    shades[Property::Glow as usize] = glow;
    shades
}

/// The same surface without light below it.
fn chalk() -> Shades {
    let mut shades = ORDINARY;
    shades[Property::Reflections as usize] = 0.0;
    shades
}

impl Studio {
    /// Make an object of another surface.
    fn dress(&mut self, part: usize, shades: &Shades) {
        let world = self.app.world_mut();
        let paint = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(dressed(shades));
        world
            .entity_mut(self.parts[part])
            .insert(MeshMaterial3d(paint));
    }

    fn lamp(&mut self, kind: LightKind, from: Vec3, intensity: f32) -> SceneLightInfo {
        let place = Transform::from_translation(from).looking_at(Vec3::Y * 0.8, Vec3::Y);
        self.patterned(kind, place, intensity)
    }
}

/// Linear light of a picture that was saved as a file.
fn saved(studio: &mut Studio, name: &str) -> Vec<[f32; 3]> {
    let folder = crate::import::tests::Folder::new();
    let path = folder.0.join(format!("{name}.exr"));
    let size = studio.size;
    studio.save_to(&path, size);
    if let Some(kept) = std::env::var_os("PENTIMENTO_SHADOW_PICTURES") {
        let kept = std::path::Path::new(&kept).join(format!("scatter-{name}.exr"));
        std::fs::copy(&path, kept).unwrap();
    }
    let light = image::open(&path).unwrap().into_rgba32f();
    assert_eq!(light.dimensions(), (size.x, size.y));
    light.pixels().map(|p| [p.0[0], p.0[1], p.0[2]]).collect()
}

/// A ball on a floor.
fn ball_scene() -> Scene {
    Scene {
        shapes: vec![
            Shape::Floor,
            Shape::Ball {
                at: Vec3::Y,
                radius: 1.0,
            },
        ],
        lights: Vec::new(),
        eye: Vec3::new(0.0, 1.5, 5.0),
        target: Vec3::new(0.0, 0.8, 0.0),
    }
}

/// Pixels in which red came farther than blue, and by how much altogether.
fn reddened(light: &[[f32; 3]]) -> (usize, f32) {
    let more = light
        .iter()
        .map(|p| p[0] - p[2])
        .filter(|more| *more > 0.02);
    more.fold((0, 0.0), |(count, sum), more| (count + 1, sum + more))
}

#[test]
#[ignore = "needs a graphics adapter"]
fn pictures_of_light_have_skin_in_water() {
    let size = UVec2::new(640, 360);
    let mut studio = Studio::editor(&ball_scene(), size);
    studio.lamp(LightKind::Directional, Vec3::new(-6.0, 3.0, 1.0), 20_000.0);
    // Grey water, so that it adds no colour of its own.
    let water = Medium {
        tint: [1.0; 3],
        color: Some([0.1; 3]),
        visibility: 12.0,
        start: 0.0,
        shafts: 0.0,
        specks: 0.0,
        ..Medium::new(MediumKind::MurkyWater)
    };
    let mut red = Vec::new();
    for (name, shades) in [("chalk", chalk()), ("skin", skin([0.6, 0.25, 0.1], 0.0))] {
        studio.dress(1, &shades);
        for (place, medium) in [("air", None), ("water", Some(water.clone()))] {
            look(&mut studio.app, LookCommand::SetMedium(medium));
            let seen = studio.patterns();
            let file = saved(&mut studio, &format!("{name}-{place}"));
            let (seen, own) = (mean(seen), mean(file.iter().map(|p| p[0])));
            let brightest = file.iter().map(|p| p[0]).fold(0.0, f32::max);
            red.push(reddened(&file));
            println!(
                "{name} in {place}: {seen} in the view, {own} in the file, {brightest} at \
                 most, {:?} reddened",
                red[red.len() - 1]
            );
            assert!((own / seen - 1.0).abs() < 0.02);
            assert!(brightest > 1.0, "light above white is kept");
        }
    }
    let [chalk_in_air, chalk_in_water, in_air, in_water] = red[..] else {
        unreachable!()
    };
    assert_eq!((chalk_in_air.0, chalk_in_water.0), (0, 0));
    assert!(in_air.0 > 500, "light bleeds into the shadow");
    assert!(in_water.0 > 500, "it is seen through the water");
    assert!(in_water.1 < in_air.1 * 0.7, "which covers some of it");
}

#[test]
#[ignore = "needs a graphics adapter"]
fn spreading_loses_no_light_of_lamps_with_shadows_and_of_surroundings() {
    let size = UVec2::new(640, 360);
    let scene = still_life();
    let mut studio = Studio::editor(&scene, size);
    let measure = |studio: &mut Studio, shades: &Shades| {
        for part in 0..scene.shapes.len() {
            studio.dress(part, shades);
        }
        studio.rest();
        studio.patterns()
    };
    let wide = skin([0.12; 3], 0.0);
    for (name, around, corners, msaa) in [
        ("area", 0.0, false, Msaa::Off),
        ("area-smooth", 0.0, false, Msaa::Sample4),
        ("surroundings", 1.0, false, Msaa::Off),
        ("corners", 1.0, true, Msaa::Off),
    ] {
        let world = studio.app.world_mut();
        let mut cameras = world.query_filtered::<&mut Msaa, With<MainCamera>>();
        *cameras.single_mut(world).unwrap() = msaa;
        let mut shading = world.resource_mut::<crate::SceneAmbientOcclusion>();
        let settings = pentimento_ipc::AmbientOcclusionSettings {
            enabled: corners,
            ..shading.settings.clone()
        };
        shading.update(settings);
        let around = Surroundings {
            kind: SurroundingsKind::SoftBox,
            brightness: around,
            background: false,
            background_color: [0.0; 3],
            ..default()
        };
        look(&mut studio.app, LookCommand::SetSurroundings(around));
        studio.frames(120);
        let plain = measure(&mut studio, &chalk());
        let spread = measure(&mut studio, &wide);
        keep(&format!("scatter-keeps-{name}"), size, &[&plain, &spread]);
        let kept = mean(spread.iter().copied()) / mean(plain.iter().copied());
        let changed = differences(&spread, &plain);
        println!("{name}: {kept} of the light, {changed:?} changed");
        assert!((kept - 1.0).abs() < 0.04, "{name}");
        assert!(changed[0] > 1.0e-3, "{name}: nothing spreads");
    }
}

/// An arm that ends in a thin curl, with two rows of suckers.
fn arm() -> Mesh {
    const RINGS: usize = 420;
    const AROUND: usize = 72;
    let middle = |t: f32| {
        let (angle, away) = (7.6 * t - 0.6, 1.05 * (1.0 - 0.78 * t));
        Vec3::new(
            away * angle.cos(),
            0.8 + away * angle.sin(),
            0.35 * (t - 0.5),
        )
    };
    let thick = |t: f32| 0.23 * (1.0 - t).powf(0.85) + 0.012;
    let frame = |t: f32| {
        let along = (middle(t + 1.0e-3) - middle(t - 1.0e-3)).normalize();
        let side = along.cross(Vec3::Z).normalize();
        (along, side, side.cross(along))
    };
    let (mut places, mut uvs, mut faces) = (Vec::new(), Vec::new(), Vec::new());
    let mut grid = |rows: usize, columns: usize, point: &dyn Fn(f32, f32) -> (Vec3, Vec2)| {
        let first = places.len() as u32;
        for i in 0..=rows {
            for j in 0..=columns {
                let (place, uv) = point(i as f32 / rows as f32, j as f32 / columns as f32);
                places.push(place.to_array());
                uvs.push(uv.to_array());
            }
        }
        let wide = columns as u32 + 1;
        for i in 0..rows as u32 {
            for j in 0..columns as u32 {
                let a = first + i * wide + j;
                faces.extend([a, a + wide, a + 1, a + 1, a + wide, a + wide + 1]);
            }
        }
    };
    let turn = std::f32::consts::TAU;
    grid(RINGS, AROUND, &|t, v| {
        let (_, side, up) = frame(t);
        let out = side * (v * turn).cos() + up * (v * turn).sin();
        (middle(t) + out * thick(t), Vec2::new(t, v * 0.7))
    });
    for sucker in 0..64 {
        let t = 0.04 + 0.93 * (sucker as f32 / 64.0).powf(0.8);
        let (along, side, up) = frame(t);
        let lean = if sucker % 2 == 0 { 0.38 } else { -0.38 };
        // The outer side of the curl, turned a little to the camera.
        let out = (side * (lean + 0.7_f32).cos() + up * (lean + 0.7_f32).sin()).normalize();
        let across = along.cross(out);
        let (at, wide) = (middle(t) + out * thick(t) * 0.97, thick(t) * 0.36);
        grid(16, 28, &|u, v| {
            // A cup: up outside, over a round rim and down into it.
            let (radius, height) = match u {
                u if u < 0.4 => (0.75 + 0.25 * u / 0.4, u / 0.4 * 0.45),
                u if u < 0.6 => {
                    let bend = (u - 0.4) / 0.2 * std::f32::consts::PI;
                    (0.9 + 0.1 * bend.cos(), 0.45 + 0.1 * bend.sin())
                }
                u => (0.8 * (1.0 - u) / 0.4, 0.45 - 0.3 * (u - 0.6) / 0.4),
            };
            let around = along * (v * turn).cos() + across * (v * turn).sin();
            let place = at + (around * radius + out * height) * wide;
            let cell = Vec2::new((sucker % 32) as f32, 0.72 * 7.0 + (sucker / 32) as f32);
            let uv = Vec2::new(
                cell.x / 32.0 + u * 0.028,
                0.72 + (cell.y - 5.04) * 0.14 + v * 0.12,
            );
            (place, uv)
        });
    }
    Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, places)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(bevy::mesh::Indices::U32(faces))
    .with_computed_area_weighted_normals()
}

/// The engine's smooth normals leave out faces of less than some two centimetres, and what
/// has no normal cannot be lit.
#[test]
fn small_faces_of_the_shown_shapes_have_normals() {
    for mesh in [arm(), blade()] {
        let of = |attribute| mesh.attribute(attribute).unwrap().as_float3().unwrap();
        let (places, normals) = (of(Mesh::ATTRIBUTE_POSITION), of(Mesh::ATTRIBUTE_NORMAL));
        let corners: Vec<_> = mesh.indices().unwrap().iter().collect();
        for face in corners.as_chunks::<3>().0 {
            let [a, b, c] = face.map(|corner| Vec3::from(places[corner]));
            // Nothing is drawn of a face without an area, as in the middle of a sucker.
            if (b - a).cross(c - a).length() > 1.0e-9 {
                for corner in face {
                    assert!(Vec3::from(normals[*corner]).length() > 0.9, "{face:?}");
                }
            }
        }
    }
}

/// A blade that bends, pointed at both ends.
fn blade() -> Mesh {
    const ROWS: usize = 160;
    const COLUMNS: usize = 48;
    let (mut places, mut uvs, mut faces) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..=ROWS {
        for j in 0..=COLUMNS {
            let (t, s) = (
                i as f32 / ROWS as f32,
                j as f32 / COLUMNS as f32 * 2.0 - 1.0,
            );
            let wide = 0.62
                * (std::f32::consts::PI * t.powf(0.8))
                    .sin()
                    .max(0.0)
                    .powf(0.75)
                + 0.004;
            let bend =
                0.25 * (t * 3.0).sin() + 0.12 * s * s + 0.03 * (t * 24.0 + s).sin() * s.abs();
            places.push([s * wide, 0.05 + 2.1 * t, bend]);
            uvs.push([s * 0.5 + 0.5, t]);
        }
    }
    let wide = COLUMNS as u32 + 1;
    for i in 0..ROWS as u32 {
        for j in 0..COLUMNS as u32 {
            let a = i * wide + j;
            faces.extend([a, a + 1, a + wide, a + 1, a + wide + 1, a + wide]);
        }
    }
    Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, places)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(bevy::mesh::Indices::U32(faces))
    .with_computed_area_weighted_normals()
}

/// Everything from nodes to a file: layers made of surfaces are worked out, shown and
/// saved. The pictures are to look at.
#[test]
#[ignore = "needs a graphics adapter"]
fn layers_made_of_surfaces_are_drawn() {
    use painting::live_layer::LiveLayer;
    use painting::procedural::{MaterialGraph, built_in_materials};
    use painting::uv_layers::UvLayerOp;
    use serde::Deserialize;

    let size = UVec2::new(640, 640);
    let cover = |studio: &mut Studio, graph: MaterialGraph| {
        let entity = studio.parts[1];
        let world = studio.app.world_mut();
        if world.get::<crate::PaintableMesh>(entity).is_none() {
            crate::paint_receivers::prepare(world, entity).unwrap();
        }
        let id = world.get::<crate::PaintableMesh>(entity).unwrap().mesh_id;
        let live = LiveLayer {
            graph: Some(graph),
            masks: default(),
        };
        let op = UvLayerOp::CreateLive("Shown".into(), live);
        let mut painting = world.resource_mut::<crate::MeshPaintingResource>();
        painting.edit_uv_layer(id, op).unwrap();
        studio.wait(|world| {
            crate::live_layers::settled(world, id, |_, _| true).is_ok()
                && !crate::live_layers::unconfirmed(world)
        });
        studio.frames(4);
        let world = studio.app.world();
        let paint = world.get::<MeshMaterial3d<StandardMaterial>>(entity);
        let materials = world.resource::<Assets<StandardMaterial>>();
        let paint = materials.get(&paint.unwrap().0).unwrap();
        println!(
            "light spreads up to {} m by {:?} with a texture: {}",
            paint.parallax_depth_scale,
            paint.parallax_mapping_method,
            paint.depth_map.is_some()
        );
    };
    let built_in = |key: &str| {
        let mut all = built_in_materials().iter();
        all.find(|m| m.key == key).unwrap().graph()
    };
    // The same nodes without light below the surface.
    let without = |key: &str| {
        let mut graph = serde_json::to_value(built_in(key)).unwrap();
        for list in ["nodes", "links"] {
            assert!(graph[list].is_array());
        }
        let surface = graph["nodes"].as_array().unwrap().iter();
        let surface = surface
            .filter(|n| n["kind"].as_str().unwrap().ends_with("Surface"))
            .map(|n| n["id"].clone())
            .next()
            .unwrap();
        let links = graph["links"].as_array_mut().unwrap();
        links.retain(|l| {
            l["to"] != surface || ["color", "roughness"].contains(&l["input"].as_str().unwrap())
        });
        for node in graph["nodes"].as_array_mut().unwrap() {
            if node["id"] == surface {
                node["kind"] = "StandardSurface".into();
                node["values"] = serde_json::json!({});
            }
        }
        MaterialGraph::deserialize(graph).unwrap()
    };
    let mixed = serde_json::json!({
        "nodes": [
            { "id": 1, "kind": "Material" },
            { "id": 2, "kind": "MixSurfaces" },
            { "id": 3, "kind": "SkinSurface",
              "values": { "color": [0.75, 0.4, 0.28], "roughness": 0.45, "reach": 25.0 } },
            { "id": 4, "kind": "StandardSurface",
              "values": { "color": [0.9, 0.6, 0.25], "roughness": 0.25, "metallic": 1.0 } },
            { "id": 5, "kind": "Noise", "values": { "size": 60.0, "detail": 3.0 } },
            { "id": 6, "kind": "MapRange",
              "values": { "from_low": 0.48, "from_high": 0.54, "to_low": 0.0, "to_high": 1.0 } },
        ],
        "links": [
            { "from": 2, "output": "surface", "to": 1, "input": "surface" },
            { "from": 3, "output": "surface", "to": 2, "input": "a" },
            { "from": 4, "output": "surface", "to": 2, "input": "b" },
            { "from": 5, "output": "value", "to": 6, "input": "value" },
            { "from": 6, "output": "value", "to": 2, "input": "factor" },
        ],
    });
    let scaled = |key: &str, reach: f32| {
        let mut graph = serde_json::to_value(built_in(key)).unwrap();
        for node in graph["nodes"].as_array_mut().unwrap() {
            if node["kind"] == "SkinSurface" {
                node["values"]["reach"] = reach.into();
                node["values"]["glow"] = 1.0.into();
            }
        }
        MaterialGraph::deserialize(graph).unwrap()
    };
    let around = |studio: &mut Studio, brightness: f32| {
        let around = Surroundings {
            kind: SurroundingsKind::SoftBox,
            brightness,
            background: false,
            background_color: [0.02, 0.05, 0.07],
            ..default()
        };
        look(&mut studio.app, LookCommand::SetSurroundings(around));
        studio.view(|view| (view.exposure, view.tone) = (11.5, ToneMapping::Aces));
    };
    type Made<'a> = Vec<(&'a str, MaterialGraph)>;
    let ball = |kind: &str, values: serde_json::Value| {
        let mut values = values;
        values["color"] = serde_json::json!([0.75, 0.4, 0.28]);
        values["roughness"] = 0.45.into();
        let graph = serde_json::json!({
            "nodes": [
                { "id": 1, "kind": "Material" },
                { "id": 2, "kind": kind, "values": values },
            ],
            "links": [{ "from": 2, "output": "surface", "to": 1, "input": "surface" }],
        });
        MaterialGraph::deserialize(graph).unwrap()
    };
    let shows: [(&str, Option<Mesh>, Vec3, Made); 4] = [
        (
            "ball",
            None,
            Vec3::new(-3.6, 3.0, 0.2),
            vec![
                ("without", ball("StandardSurface", serde_json::json!({}))),
                (
                    "skin",
                    ball("SkinSurface", serde_json::json!({ "reach": 25.0 })),
                ),
            ],
        ),
        (
            "arm",
            Some(arm()),
            Vec3::new(1.4, 2.6, -3.4),
            vec![("without", without("skin")), ("skin", scaled("skin", 9.0))],
        ),
        (
            "leaf",
            Some(blade()),
            Vec3::new(-1.2, 3.2, -3.6),
            vec![("without", without("leaf")), ("leaf", built_in("leaf"))],
        ),
        (
            "mix",
            None,
            Vec3::new(-3.6, 3.0, 1.0),
            vec![("mask", MaterialGraph::deserialize(mixed).unwrap())],
        ),
    ];
    for (name, mesh, lamp, graphs) in shows {
        let mut studio = Studio::editor(
            &Scene {
                eye: Vec3::new(0.0, 1.5, 4.2),
                target: Vec3::new(0.0, 1.05, 0.0),
                ..ball_scene()
            },
            size,
        );
        if let Some(mesh) = mesh {
            let world = studio.app.world_mut();
            let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
            let sides = StandardMaterial {
                double_sided: name == "leaf",
                cull_mode: match name {
                    "leaf" => None,
                    _ => StandardMaterial::default().cull_mode,
                },
                ..default()
            };
            let sides = world.resource_mut::<Assets<StandardMaterial>>().add(sides);
            world.entity_mut(studio.parts[1]).insert((
                Mesh3d(mesh),
                MeshMaterial3d(sides),
                Transform::default(),
            ));
        }
        studio.lamp(LightKind::Spot, lamp, 4.0e6);
        around(&mut studio, 0.03);
        studio.frames(90);
        let mut seen = Vec::new();
        for (kind, graph) in graphs {
            cover(&mut studio, graph);
            seen.push(studio.patterns());
            studio.save(&format!("scatter-{name}-{kind}"));
        }
        if let [plain, shown] = &seen[..] {
            let changed = differences(shown, plain);
            println!("{name}: {changed:?} changed");
            assert!(changed[0] > 3.0e-4, "{name}: the surface shows nothing");
        }
    }
}

/// Prints times of the graphics card at 1920 by 1080.
#[test]
#[ignore = "measures time"]
fn time_of_scattering() {
    let near = Scene {
        eye: Vec3::new(0.0, 1.2, 2.9),
        target: Vec3::new(0.0, 1.0, 0.0),
        ..ball_scene()
    };
    for large in [false, true] {
        let mut studio = Studio::editor(&near, UVec2::new(1920, 1080));
        if large {
            let world = studio.app.world_mut();
            let mesh = world.resource_mut::<Assets<Mesh>>().add(hills());
            let place =
                Transform::from_xyz(0.0, 1.0, 0.0).with_rotation(Quat::from_rotation_x(1.2));
            world
                .entity_mut(studio.parts[1])
                .insert((Mesh3d(mesh), place));
        }
        studio.lamp(LightKind::Directional, Vec3::new(-4.0, 5.0, 3.0), 10_000.0);
        for (name, shades) in [
            ("ordinary", chalk()),
            ("spreads 1 cm", skin([0.01, 0.004, 0.002], 0.0)),
            ("spreads 20 cm", skin([0.2, 0.08, 0.04], 0.0)),
            ("spreads 20 cm and glows", skin([0.2, 0.08, 0.04], 1.0)),
        ] {
            studio.dress(1, &shades);
            studio.patterns();
            studio.frames(120);
            let started = std::time::Instant::now();
            studio.frames(60);
            let frame = started.elapsed().as_secs_f64() * 1000.0 / 60.0;
            let faces = if large { "5 million faces" } else { "a ball" };
            println!("{faces}, {name}: {frame:.2} ms a frame");
            let store = studio.app.world().resource::<DiagnosticsStore>();
            let mut whole = 0.0;
            for d in store.iter() {
                let path = d.path().as_str();
                let recent = d
                    .measurement()
                    .is_some_and(|m| m.time.elapsed().as_secs() < 1);
                if path.ends_with("elapsed_gpu") && recent {
                    let time = d.average().unwrap_or_default();
                    whole += time;
                    if time > 0.02 {
                        println!("    {path}: {time:.3} ms");
                    }
                }
            }
            println!("    all together: {whole:.3} ms");
        }
    }
}
