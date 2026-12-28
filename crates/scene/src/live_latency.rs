//! How long a changed material takes to show, from the command of an interface to the
//! textures of the object, with every frame in between.
//!
//! It draws with a real renderer, so it needs a graphics adapter; `WGPU_ADAPTER_NAME`
//! chooses one. `docs/performance/live-materials.md` says how to run it and holds the
//! results.

use crate::*;
use bevy::camera::RenderTarget;
use bevy::render::render_resource::TextureFormat;
use bevy::render::renderer::RenderAdapterInfo;
use painting::procedural::{MaterialGraph, NodeKind, ParamValue, built_in_materials};
use pentimento_ipc::{EditMode, LiveLayerCommand, PaintCommand, UiToBevy, UvLayerCommand};
use std::collections::HashSet;
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

/// One picture each sixtieth of a second, as on a screen.
const FRAME: Duration = Duration::from_micros(16_667);
/// Texels looked at in each texture.
const LOOKS: usize = 4096;

/// The lumpy ball of `procedural_profile`: 99,000 triangles for 316 sectors.
pub(crate) fn ball(sectors: u32) -> Mesh {
    let stacks = sectors / 2;
    let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..=stacks {
        let polar = PI * i as f32 / stacks as f32;
        for j in 0..=sectors {
            let angle = TAU * (j % sectors) as f32 / sectors as f32;
            let d = Vec3::new(
                polar.sin() * angle.cos(),
                polar.cos(),
                -polar.sin() * angle.sin(),
            );
            let lumps = (d * 9.0).to_array().map(f32::sin);
            let radius = 0.5 + 0.06 * lumps[0] * lumps[1] * lumps[2];
            positions.push((d * radius).to_array());
            uvs.push([j as f32 / sectors as f32, i as f32 / stacks as f32]);
        }
    }
    for i in 0..stacks {
        for j in 0..sectors {
            let a = i * (sectors + 1) + j;
            let b = a + sectors + 1;
            if i > 0 {
                indices.extend([a, b, a + 1]);
            }
            if i + 1 < stacks {
                indices.extend([a + 1, b, b + 1]);
            }
        }
    }
    Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_indices(bevy::mesh::Indices::U32(indices))
    .with_computed_smooth_normals()
}

pub(crate) struct Frame {
    /// Since the command, at the end of the frame.
    at: Duration,
    /// Work of the frame without the wait for the next one.
    cost: Duration,
    looks: Vec<[f32; 3]>,
}

pub(crate) struct Bench {
    pub(crate) app: App,
    /// What the camera sees.
    pub(crate) target: Handle<Image>,
    pub(crate) object: Entity,
    pub(crate) id: u32,
    pub(crate) layer: u32,
    edits: u32,
}

impl Bench {
    pub(crate) fn new(sectors: u32, size: u32) -> Self {
        let mut app = App::new();
        crate::offscreen::graphics(&mut app, bevy::render::RenderPlugin::default())
            .init_resource::<OutboundUiMessages>()
            .init_resource::<FrontendInputBlockState>()
            .init_resource::<crate::project::ProjectState>()
            .add_plugins((
                EditModePlugin,
                PaintModePlugin,
                PaintingSystemPlugin,
                MeshPaintModePlugin,
                MeshPaintingSystemPlugin,
                ProjectionModePlugin,
                ProjectionPaintingPlugin,
                CanvasPlanePlugin,
            ));
        // Skin and leaves have their texture only where the shaders can read it.
        #[cfg(feature = "atmosphere")]
        app.add_plugins(crate::look::ScatteringPlugin);
        #[cfg(feature = "sculpting")]
        app.init_resource::<SculptState>()
            .init_resource::<crate::sculpt_mode::SculptingData>();
        app.finish();
        app.cleanup();
        if let Some(mut card) = app
            .world_mut()
            .get_resource_mut::<crate::live_gpu::LiveCard>()
        {
            card.off = std::env::var_os("LIVE_WITHOUT_CARD").is_some();
        }
        let world = app.world_mut();
        let target = Image::new_target_texture(1280, 720, TextureFormat::Rgba8UnormSrgb, None);
        let target = world.resource_mut::<Assets<Image>>().add(target);
        world.spawn((
            MainCamera,
            OrbitCamera::default(),
            Camera3d::default(),
            bevy::camera::Hdr,
            bevy::core_pipeline::tonemapping::Tonemapping::AcesFitted,
            RenderTarget::Image(target.clone().into()),
            Transform::from_xyz(0., 0., 1.6).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        world.spawn((
            DirectionalLight::default(),
            Transform::from_xyz(1., 2., 3.).looking_at(Vec3::ZERO, Vec3::Y),
        ));
        let mesh = world.resource_mut::<Assets<Mesh>>().add(ball(sectors));
        let material = StandardMaterial::default();
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(material);
        let object = world
            .spawn((
                Name::new("Ball"),
                Selectable { id: "ball".into() },
                // Paint mode makes the selected object ready.
                Selected,
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::default(),
                Visibility::Visible,
            ))
            .id();
        let mut bench = Self {
            app,
            target,
            object,
            id: 0,
            layer: 0,
            edits: 0,
        };
        bench.rest(5);
        let mode = EditMode::Paint;
        bench.send(UiToBevy::SetEditMode { mode });
        bench.rest(10);
        crate::uv_layer_scene::resize(bench.app.world_mut(), object, size).unwrap();
        bench.rest(10);
        bench.id = bench
            .app
            .world()
            .get::<PaintableMesh>(object)
            .unwrap()
            .mesh_id;
        bench
    }
    pub(crate) fn send(&mut self, command: UiToBevy) {
        assert!(dispatch_brush_ui_command(self.app.world_mut(), &command));
    }
    fn live(&mut self, command: LiveLayerCommand) {
        let command = UvLayerCommand::Live { command };
        self.send(UiToBevy::PaintCommand(PaintCommand::UvLayers { command }));
    }
    pub(crate) fn rest(&mut self, frames: usize) {
        for _ in 0..frames {
            self.app.update();
        }
    }
    fn settled(&self) -> bool {
        crate::live_layers::settled(self.app.world(), self.id, |_, _| true).is_ok()
    }
    pub(crate) fn wait(&mut self) {
        let started = Instant::now();
        while !self.settled() {
            self.app.update();
            assert!(started.elapsed().as_secs() < 120, "a live layer hangs");
            std::thread::sleep(Duration::from_millis(2));
        }
        self.rest(10);
    }
    pub(crate) fn create(&mut self, key: &str) {
        let material = key.into();
        self.live(LiveLayerCommand::CreateMaterial { material });
        self.app.update();
        let painting = self.app.world().resource::<MeshPaintingResource>();
        self.layer = painting.uv_layers(self.id).unwrap().document().active_layer;
        self.wait();
    }
    pub(crate) fn set(&mut self, graph: &MaterialGraph, run: u32) {
        self.edits += 1;
        self.live(LiveLayerCommand::SetGraph {
            layer_id: self.layer,
            graph: serde_json::to_value(graph).unwrap(),
            edit: self.edits,
            run,
        });
    }
    /// Some texels of everything the object shows, from 0 to 1.
    fn looks(&self) -> Vec<[f32; 3]> {
        let world = self.app.world();
        let color = world.get::<MeshPaintTexture>(self.object);
        let gloss = world.get::<crate::material_paint::PaintedMaterial>(self.object);
        let relief = world.get::<crate::painted_relief::PaintedRelief>(self.object);
        let shown = [
            color.map(|t| &t.image_handle),
            gloss.filter(|g| g.bound).map(|g| &g.image),
            relief.filter(|r| r.bound).map(|r| &r.image),
        ];
        let images = world.resource::<Assets<Image>>();
        let mut looks = Vec::new();
        for image in shown.into_iter().flatten() {
            let image = images.get(image).unwrap();
            let texels = image.data.as_ref().unwrap().as_chunks::<4>().0;
            let packed = image.texture_descriptor.format == TextureFormat::Rgb10a2Unorm;
            // An odd step visits every column.
            let step = (texels.len() / LOOKS) | 1;
            looks.extend(texels.iter().step_by(step).take(LOOKS).map(|t| {
                let bits = u32::from_le_bytes(*t);
                match packed {
                    true => [0, 10, 20].map(|s| (bits >> s & 1023) as f32 / 1023.0),
                    false => [0, 8, 16].map(|s| (bits >> s & 255) as f32 / 255.0),
                }
            }));
        }
        looks
    }
    /// Change the material and follow it until it is certainly finished.
    pub(crate) fn follow(&mut self, graph: &MaterialGraph) -> Vec<Frame> {
        let started = Instant::now();
        self.set(graph, 0);
        let mut frames = Vec::new();
        let mut quiet = 0;
        // Something that shows early may still be replaced by something finer.
        while quiet < 10 {
            let from = Instant::now();
            self.app.update();
            frames.push(Frame {
                at: started.elapsed(),
                cost: from.elapsed(),
                looks: self.looks(),
            });
            quiet = if self.settled() { quiet + 1 } else { 0 };
            assert!(started.elapsed().as_secs() < 120, "a live layer hangs");
            std::thread::sleep(FRAME.saturating_sub(from.elapsed()));
        }
        frames
    }
}

/// Whether two looks cannot be told apart: two steps of eight bits, but for a few
/// texels at the border between two pieces of a pattern.
fn alike(a: &[[f32; 3]], b: &[[f32; 3]]) -> bool {
    let off =
        |(a, b): (&[f32; 3], &[f32; 3])| a.iter().zip(b).any(|(a, b)| (a - b).abs() > 2.5 / 255.0);
    a.len() == b.len() && a.iter().zip(b).filter(|p| off(*p)).count() * 250 <= a.len()
}

/// Settings that are numbers and in use, by how many nodes they reach.
fn settings(graph: &MaterialGraph) -> Vec<(usize, u32, String)> {
    let mut all = Vec::new();
    for node in &graph.nodes {
        let mut reached = HashSet::from([node.id]);
        while let Some(next) = graph
            .links
            .iter()
            .find(|l| reached.contains(&l.from) && !reached.contains(&l.to))
        {
            reached.insert(next.to);
        }
        for (key, value) in &node.values {
            let linked = graph
                .links
                .iter()
                .any(|l| l.to == node.id && l.input == *key);
            if matches!(value, ParamValue::Number(_)) && !linked && key != "seed" {
                all.push((reached.len(), node.id, key.clone()));
            }
        }
    }
    all.sort();
    all
}

/// The graph with some of its numbers a little different.
pub(crate) fn changed(graph: &MaterialGraph, which: impl Fn(u32, &str) -> bool) -> MaterialGraph {
    let mut graph = graph.clone();
    for (_, id, key) in settings(&graph) {
        if !which(id, &key) {
            continue;
        }
        for by in [0.93, 1.07, 1.0] {
            let mut next = graph.clone();
            let node = next.nodes.iter_mut().find(|n| n.id == id).unwrap();
            if let Some(ParamValue::Number(v)) = node.values.get_mut(&key) {
                *v *= by;
            }
            if next.check().is_ok() {
                graph = next;
                break;
            }
        }
    }
    graph
}

fn milliseconds(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}
fn median(mut all: Vec<f64>) -> f64 {
    all.sort_by(f64::total_cmp);
    all[all.len() / 2]
}

fn wanted(name: &str, start: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| start.into())
}

#[test]
#[ignore = "measures for minutes and needs a graphics adapter"]
fn benchmark_changed_materials() {
    let sectors = wanted("LIVE_SECTORS", "316").parse().unwrap();
    let size = wanted("LIVE_TEXELS", "2048").parse().unwrap();
    let repeats: usize = wanted("LIVE_REPEATS", "5").parse().unwrap();
    let materials = wanted("LIVE_MATERIALS", "wood,ceramic_tiles,marble,mossy_rock");
    let mut bench = Bench::new(sectors, size);
    let adapter = bench.app.world().resource::<RenderAdapterInfo>();
    println!(
        "live_latency,adapter={},texels={size},sectors={sectors}",
        adapter.name
    );
    for key in materials.split(',') {
        let started = Instant::now();
        bench.create(key);
        println!(
            "live_latency,material={key},case=created,settled_ms={:.0}",
            milliseconds(started.elapsed())
        );
        let material = built_in_materials().iter().find(|m| m.key == key).unwrap();
        let graph = material.graph();
        assert!(graph.nodes.iter().any(|n| n.kind == NodeKind::Material));
        let all = settings(&graph);
        let (first, last) = (all.first().unwrap().clone(), all.last().unwrap().clone());
        let cases = [
            ("all_settings", changed(&graph, |_, _| true)),
            (
                "early_setting",
                changed(&graph, |id, k| (id, k) == (last.1, &last.2)),
            ),
            (
                "late_setting",
                changed(&graph, |id, k| (id, k) == (first.1, &first.2)),
            ),
        ];
        for (case, other) in cases {
            let (mut seen, mut worst, mut idle, mut total) =
                (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for turn in 0..repeats * 2 {
                let frames = bench.follow(if turn % 2 == 0 { &other } else { &graph });
                let last = &frames.last().unwrap().looks;
                let visible = frames.iter().rposition(|f| !alike(&f.looks, last));
                let visible = visible.map_or(0, |i| i + 1);
                seen.push(milliseconds(frames[visible].at));
                let costs = |f: &[Frame]| f.iter().map(|f| milliseconds(f.cost)).collect();
                let cost: Vec<f64> = costs(&frames);
                worst.push(cost.iter().copied().fold(0.0, f64::max));
                idle.push(median(costs(&frames[frames.len() - 9..])));
                total.push(milliseconds(frames[frames.len() - 10].at));
            }
            let slowest = seen.iter().copied().fold(0.0, f64::max);
            println!(
                "live_latency,material={key},case={case},visible_median_ms={:.1},visible_worst_ms={slowest:.1},longest_frame_median_ms={:.1},idle_frame_ms={:.1},settled_median_ms={:.1}",
                median(seen),
                median(worst),
                median(idle),
                median(total),
            );
        }
        // A setting that is dragged for two seconds, with a change in every frame.
        let (started, mut frames, mut last, mut shown) =
            (Instant::now(), Vec::new(), bench.looks(), 0);
        for turn in 0..120 {
            let from = Instant::now();
            let by = 1.0 + 0.1 * (turn as f32 * 0.1).sin();
            let mut dragged = graph.clone();
            let node = dragged
                .nodes
                .iter_mut()
                .find(|n| n.id == all.last().unwrap().1);
            let value = node.unwrap().values.get_mut(&all.last().unwrap().2);
            if let Some(ParamValue::Number(v)) = value {
                *v *= by;
            }
            if dragged.check().is_ok() {
                bench.set(&dragged, 1000);
            }
            bench.app.update();
            frames.push(milliseconds(from.elapsed()));
            let now = bench.looks();
            shown += usize::from(now != last);
            last = now;
            std::thread::sleep(FRAME.saturating_sub(from.elapsed()));
        }
        frames.sort_by(f64::total_cmp);
        println!(
            "live_latency,material={key},case=drag,pictures_a_second={:.1},frame_median_ms={:.1},frame_95_ms={:.1},frame_worst_ms={:.1}",
            shown as f64 / started.elapsed().as_secs_f64(),
            frames[60],
            frames[114],
            frames[119]
        );
        bench.wait();
        let layer_id = bench.layer;
        let command = UvLayerCommand::Delete { layer_id };
        bench.send(UiToBevy::PaintCommand(PaintCommand::UvLayers { command }));
        bench.rest(10);
    }
}

/// Where the main thread spends its time once all of a texture is new.
#[test]
#[ignore = "measures for a while and needs a graphics adapter"]
fn benchmark_showing_a_whole_texture() {
    use bevy::ecs::system::RunSystemOnce;
    let mut bench = Bench::new(316, 2048);
    bench.create("mossy_rock");
    let id = bench.id;
    let mut all: [Vec<f64>; 4] = Default::default();
    for _ in 0..9 {
        let world = bench.app.world_mut();
        let mut time = |i: usize, work: &mut dyn FnMut()| {
            let from = Instant::now();
            work();
            all[i].push(milliseconds(from.elapsed()));
        };
        time(0, &mut || {
            world
                .resource_mut::<MeshPaintingResource>()
                .sync_active_layer(id);
        });
        time(1, &mut || {
            world
                .run_system_once(crate::material_paint::upload_painted_material)
                .unwrap();
        });
        time(2, &mut || {
            world
                .run_system_once(crate::painted_relief::upload_painted_relief)
                .unwrap();
        });
        time(3, &mut || {
            world
                .run_system_once(crate::mesh_painting_system::upload_mesh_dirty_tiles)
                .unwrap();
        });
        bench.app.update();
    }
    let [sync, gloss, relief, color] = all.map(median);
    println!(
        "live_showing,sync_ms={sync:.1},gloss_ms={gloss:.1},relief_ms={relief:.1},color_ms={color:.1}"
    );
}
