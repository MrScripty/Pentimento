//! The card has to agree with the processor's evaluator, which is the reference.
//!
//! `WGPU_ADAPTER_NAME` chooses the card, as in the whole program.

use super::Card;
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::tasks::block_on;
use painting::SurfaceAtlas;
use painting::live_layer::{Kept, LiveLayer, LivePlanes};
use painting::procedural::catalog::{Control, MASK_SHAPE, MASKS, NODES, Setting, SocketType};
use painting::procedural::{
    GraphLink, GraphNode, MaskKind, MaskLayer, MaskStack, MaterialGraph, NodeKind, Painted,
    ParamValue, Placement, Program, SurfaceInputs, Values, built_in_materials,
};
use painting::spare::Spare;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const SIZE: u32 = 256;
/// Differences that nobody can see: half a step of a picture of eight bits, or two
/// thousandths of the range of a height.
const NEAR: f32 = 0.002;
/// Share of the texels that may differ by more. They lie on the border between two
/// pieces of a pattern, where the last bit decides for one side.
const BORDER: f32 = 0.002;

fn device() -> (wgpu::Device, wgpu::Queue, String) {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let name = std::env::var("WGPU_ADAPTER_NAME")
        .unwrap_or_default()
        .to_lowercase();
    let all = block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    let mut all: Vec<_> = all
        .into_iter()
        .filter(|a| a.get_info().device_type != wgpu::DeviceType::Cpu)
        .filter(|a| a.get_info().name.to_lowercase().contains(&name))
        .collect();
    all.sort_by_key(|a| a.get_info().device_type != wgpu::DeviceType::DiscreteGpu);
    let adapter = all.first().expect("this test needs a graphics card");
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    (device, queue, adapter.get_info().name)
}

fn card() -> Arc<Card> {
    let (device, queue, name) = device();
    println!("card: {name}");
    Card::new(device, queue).expect("the card is of use")
}

fn surface(size: u32) -> SurfaceInputs {
    surface_of(&crate::live_latency::ball(40), size)
}

/// A ball in a ring, which hide parts of each other and of themselves.
fn ball_in_ring(size: u32) -> SurfaceInputs {
    let half = |mut mesh: Mesh, from: f32| {
        let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute_mut(Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("the shape has a layout");
        };
        for uv in uvs {
            uv[0] = from + uv[0] * 0.49;
        }
        mesh.remove_attribute(Mesh::ATTRIBUTE_TANGENT);
        mesh
    };
    let mut mesh = half(crate::live_latency::ball(40), 0.0);
    let ring = Torus::new(0.45, 0.9).mesh().build();
    mesh.merge(&half(ring, 0.5)).unwrap();
    surface_of(&mesh, size)
}

fn surface_of(mesh: &Mesh, size: u32) -> SurfaceInputs {
    let mesh = crate::surface_cache::build(mesh).unwrap();
    let atlas = SurfaceAtlas::new(mesh, size, size).unwrap();
    let placement = Placement {
        linear: Mat3::from_rotation_y(0.4) * Mat3::from_diagonal(Vec3::new(1.0, 1.3, 0.9)),
        origin: Vec3::new(0.3, -0.2, 1.0),
        object: 7,
        ..Placement::default()
    };
    SurfaceInputs::of_atlas(&atlas, placement)
}

/// The greatest difference, and the share of texels that differ visibly.
#[derive(Default)]
struct Apart {
    most: f32,
    share: f32,
}

fn compare(card: &Card, live: &LiveLayer, inputs: &SurfaceInputs) -> Apart {
    compare_on(card, live, live, inputs, inputs, NEAR)
}

/// Compare `live` by the processor with `other` by the card, each on its own surface.
/// What one of them has measured is not known to the other.
fn compare_on(
    card: &Card,
    live: &LiveLayer,
    other: &LiveLayer,
    inputs: &SurfaceInputs,
    others: &SurfaceInputs,
    near: f32,
) -> Apart {
    let program = live.program().unwrap();
    let (width, height) = inputs.texels().dimensions();
    let count = (width * height) as usize;
    let mask: Vec<f32> = (0..count).map(|i| (i % 97) as f32 / 96.0).collect();
    let below: Vec<[f32; 4]> = (0..count)
        .map(|i| {
            let a = (i % 5) as f32 / 4.0;
            [a * 0.8, a * (i % 31) as f32 / 30.0, a * 0.1, a]
        })
        .collect();
    let painted = Painted {
        mask: Some(&mask),
        below: Some(&below),
    };
    let stop = AtomicBool::new(false);
    let whole = (0, 0, width, height);
    let reference = LivePlanes::evaluate(live, &program, inputs, painted, whole, &stop).unwrap();
    let program = other.program().unwrap();
    let sources = program.sources(others, painted, &stop).unwrap();
    let plan = program.plan(others);
    let found = card.run(&plan, &sources, others.texels().len(), &stop);
    let found = found.expect("the card works");
    let made = found.read(|texels| {
        let (kept, spare) = (Kept::default(), Spare::default());
        LivePlanes::of_texels(other, &program, texels, others, kept, &spare)
    });
    let made = made.unwrap().unwrap();
    let mut apart = Apart::default();
    let mut far = vec![false; count];
    let channels = reference.channels().into_iter().zip(made.channels());
    for (channel, (a, b)) in channels.enumerate() {
        assert_eq!(a.len(), b.len());
        // The last one has plane after plane, the others all numbers of a texel together.
        let planes = channel == 4;
        let parts = (a.len() / count).max(1);
        // Heights have no range of their own.
        let range = a.iter().fold(1.0f32, |most, v| most.max(v.abs()));
        for (i, (a, b)) in a.iter().zip(&b).enumerate() {
            let off = (a - b).abs() / range;
            apart.most = apart.most.max(off);
            far[if planes { i % count } else { i / parts }] |= off > near;
        }
    }
    let far = far.into_iter().filter(|far| *far).count();
    apart.share = far as f32 / inputs.texels().len() as f32;
    apart
}

/// Without this, the other tests could pass because they compare nothing.
#[test]
#[ignore = "needs a graphics card"]
fn a_small_change_of_a_setting_counts_as_a_difference() {
    let (card, inputs) = (card(), surface(SIZE));
    let noise = |size| {
        let values = Values::from([("size".to_owned(), ParamValue::Number(size))]);
        showing(NodeKind::Noise, values, "value", First::LinkedUnlessLength)
    };
    let apart = compare_on(&card, &noise(20.0), &noise(20.4), &inputs, &inputs, NEAR);
    assert!(apart.share > 0.5, "{}", apart.share);
}

/// A number from 0 to 1 that follows from the last one.
fn chance(state: &mut u32) -> f32 {
    *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*state >> 8) as f32 / (1 << 24) as f32
}

/// Some allowed value of a setting. The `turn`th takes the `turn`th of all choices.
fn any_value(setting: &Setting, turn: usize, state: &mut u32) -> Option<ParamValue> {
    Some(match setting.control {
        Control::Number {
            min, max, start, ..
        } => {
            // Mostly near where it starts, where materials are.
            let far = chance(state);
            let v = min + (max - min) * chance(state);
            ParamValue::Number((start + (v - start) * far * far).clamp(min, max))
        }
        Control::Color { .. } => ParamValue::Triple([0; 3].map(|_| chance(state))),
        Control::Vector {
            min, max, start, ..
        } => {
            let part = chance(state) * 0.2;
            let near = |s: f32, r: f32| (s + (min + (max - min) * r - s) * part).clamp(min, max);
            ParamValue::Triple(start.map(|s| near(s, chance(state))))
        }
        Control::Toggle { .. } => ParamValue::Toggle(chance(state) < 0.5),
        Control::Choice { options, .. } => {
            ParamValue::Choice(options[turn % options.len()].value.into())
        }
        Control::Seed => ParamValue::Number((chance(state) * 1000.0).floor()),
        Control::Ramp { .. } | Control::Surface { .. } | Control::Link { .. } => return None,
    })
}

fn node(id: u32, kind: NodeKind, values: Values) -> GraphNode {
    GraphNode {
        id,
        kind,
        values,
        at: [0.0; 2],
    }
}
fn link(from: u32, output: &str, to: u32, input: &str) -> GraphLink {
    GraphLink {
        from,
        output: output.into(),
        to,
        input: input.into(),
    }
}

/// Whether another node gives the first setting of a node its value.
#[derive(Clone, Copy, PartialEq)]
enum First {
    Linked,
    /// Only unless it is a length. The linked ones are so short that a pattern of that
    /// size fades to a plain grey, which would hide a wrong pattern.
    LinkedUnlessLength,
}

fn is_length(setting: &Setting) -> bool {
    matches!(setting.control, Control::Number { unit: "cm", .. })
}

/// A material that shows one output of a node as its colour and as its height, which
/// is not cut off at 0 and 1. A surface shows as itself, and mixes with skin.
fn showing(kind: NodeKind, values: Values, output: &str, linked: First) -> LiveLayer {
    let set = |key: &str, value| (key.to_owned(), value);
    let end = Values::from([
        set("lay_height", ParamValue::Toggle(true)),
        set("depth", ParamValue::Number(1.0)),
    ]);
    // Places and a changing value, so that calculations have something to work on.
    let noise = Values::from([set("size", ParamValue::Number(20.0))]);
    let mut graph = MaterialGraph {
        nodes: vec![
            node(0, NodeKind::Material, end),
            node(1, kind, values),
            node(2, NodeKind::Noise, noise),
        ],
        links: vec![link(1, output, 0, "color"), link(1, output, 0, "height")],
    };
    if kind.info().outputs[0].socket == SocketType::Surface {
        graph.links = vec![link(1, output, 0, "surface")];
        if kind == NodeKind::MixSurfaces {
            graph
                .nodes
                .push(node(3, NodeKind::SkinSurface, Values::new()));
            graph.links.push(link(3, "surface", 1, "b"));
        }
    }
    let first = kind.info().inputs.iter().find(|i| i.socket.is_some());
    let first = first.filter(|i| i.socket != Some(SocketType::Vector));
    if let Some(first) = first.filter(|i| linked == First::Linked || !is_length(i)) {
        let from = match first.socket {
            Some(SocketType::Color) => "color",
            _ => "value",
        };
        graph.links.push(link(2, from, 1, first.key));
    }
    LiveLayer {
        graph: Some(graph),
        masks: MaskStack::default(),
    }
}

fn check(name: &str, apart: &Apart) -> bool {
    let fine = apart.share <= BORDER;
    if !fine || apart.most > NEAR {
        println!("{name}: most {:.5}, share {:.5}", apart.most, apart.share);
    }
    fine
}

#[test]
#[ignore = "needs a graphics card"]
fn every_node_looks_the_same_from_the_card() {
    let (card, inputs) = (card(), surface(SIZE));
    let (mut bad, mut state, mut count) = (Vec::new(), 1, 0);
    for info in NODES.iter().filter(|n| n.kind != NodeKind::Material) {
        let most = info.inputs.iter().map(|s| match s.control {
            Control::Choice { options, .. } => options.len(),
            _ => 1,
        });
        // Every choice at least once, together with changing numbers.
        let turns = most.max().unwrap_or(1).max(3);
        for turn in 0..turns {
            let mut values = Values::new();
            if turn > 0 || turns > 3 {
                for (at, setting) in info.inputs.iter().enumerate() {
                    if let Some(value) = any_value(setting, turn + at, &mut state) {
                        values.insert(setting.key.into(), value);
                    }
                }
            }
            let ways = [First::LinkedUnlessLength, First::Linked];
            let first = info.inputs.iter().find(|i| i.socket.is_some());
            let ways = &ways[..1 + usize::from(first.is_some_and(is_length))];
            for (output, way) in info
                .outputs
                .iter()
                .flat_map(|o| ways.iter().map(move |w| (o, w)))
            {
                let live = showing(info.kind, values.clone(), output.key, *way);
                if live.check().is_err() {
                    continue;
                }
                count += 1;
                let linked = if *way == First::Linked { " linked" } else { "" };
                let name = format!("{:?}.{} {turn}{linked}", info.kind, output.key);
                if !check(&name, &compare(&card, &live, &inputs)) {
                    println!("  {values:?}");
                    bad.push(name);
                }
            }
        }
    }
    println!("{count} graphs compared");
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
#[ignore = "needs a graphics card"]
fn every_mask_looks_the_same_from_the_card() {
    let (card, inputs) = (card(), surface(SIZE));
    let (mut bad, mut state) = (Vec::new(), 5);
    for info in MASKS.iter() {
        for turn in 0..9 {
            let mask = |id, kind, turn: usize, state: &mut u32| {
                let own = MASKS.iter().find(|m| m.kind == kind).unwrap().settings;
                let settings = own.iter().chain(MASK_SHAPE);
                let value = |s: &Setting| Some((s.key.to_owned(), any_value(s, turn, state)?));
                MaskLayer {
                    id,
                    kind,
                    on: true,
                    values: settings.filter_map(value).collect(),
                    graph: (kind == MaskKind::Graph).then(|| built_in_materials()[2].graph()),
                }
            };
            let masks = vec![
                mask(0, MaskKind::Noise, 0, &mut state),
                mask(1, info.kind, turn, &mut state),
            ];
            let live = LiveLayer {
                graph: None,
                masks: MaskStack { masks },
            };
            live.check().unwrap();
            let name = format!("{:?} {turn}", info.kind);
            if !check(&name, &compare(&card, &live, &inputs)) {
                bad.push(name);
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
#[ignore = "needs a graphics card"]
fn every_material_looks_the_same_from_the_card() {
    let (card, inputs) = (card(), surface(SIZE));
    let mut bad = Vec::new();
    for material in built_in_materials() {
        let live = LiveLayer {
            graph: Some(material.graph()),
            masks: MaskStack::default(),
        };
        let apart = compare(&card, &live, &inputs);
        println!(
            "{}: most {:.5}, share {:.5}",
            material.key, apart.most, apart.share
        );
        if apart.share > BORDER {
            bad.push(material.key);
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// Rays end a little elsewhere on the card, which has no numbers of 64 bits. A step of
/// 1 in 64 is one ray more or less. This picture shows for a moment only.
#[test]
#[ignore = "needs a graphics card"]
fn rays_measure_almost_the_same_on_the_card() {
    const ONE_RAY: f32 = 1.0 / 64.0 + NEAR;
    const FEW: f32 = 0.005;
    let card = card();
    let choice = |key: &str, value: &str| (key.to_owned(), ParamValue::Choice(value.into()));
    let cases = [
        (NodeKind::Occlusion, "hidden", vec![]),
        (NodeKind::Thickness, "thick", vec![]),
        (NodeKind::Light, "value", vec![choice("from", "Sun")]),
        (NodeKind::Light, "value", vec![choice("from", "Point")]),
    ];
    let mut bad = Vec::new();
    // Few texels are measured one by one, many by probes.
    for size in [128, 512] {
        for (kind, output, values) in &cases {
            let live = showing(
                *kind,
                values.iter().cloned().collect(),
                output,
                First::LinkedUnlessLength,
            );
            let (ours, theirs) = (ball_in_ring(size), ball_in_ring(size));
            let program = live.program().unwrap();
            let stop = AtomicBool::new(false);
            let sources = program.sources(&theirs, Painted::default(), &stop).unwrap();
            let plan = program.plan(&theirs);
            assert!(
                plan.sources.iter().any(|s| sources.rays(s).is_some()),
                "the card has rays to follow"
            );
            let apart = compare_on(&card, &live, &live, &ours, &theirs, ONE_RAY);
            println!(
                "{kind:?} {values:?} {size}: most {:.5}, share {:.5}",
                apart.most, apart.share
            );
            if apart.share > FEW {
                bad.push((kind, size));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
#[ignore = "needs a graphics card"]
fn a_lost_card_only_leaves_the_work_to_the_processor() {
    let (device, queue, _) = device();
    let card = Card::new(device.clone(), queue).unwrap();
    let inputs = surface(SIZE);
    let program = Program::material(&built_in_materials()[0].graph()).unwrap();
    let stop = AtomicBool::new(false);
    let sources = program.sources(&inputs, Painted::default(), &stop).unwrap();
    let plan = program.plan(&inputs);
    let run = |stop: &AtomicBool| card.run(&plan, &sources, inputs.texels().len(), stop);
    assert!(run(&stop).is_some());
    // Stopped work is no failure.
    assert!(run(&AtomicBool::new(true)).is_none());
    assert!(run(&stop).is_some());
    device.destroy();
    assert!(run(&stop).is_none());
    assert!(!card.works());
    assert!(run(&stop).is_none());
}

#[test]
#[ignore = "needs a graphics card"]
fn a_card_with_small_limits_is_left_alone_or_does_the_same() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let all = block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
    let adapter = all
        .into_iter()
        .next()
        .expect("this test needs a graphics card");
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
        ..Default::default()
    }))
    .unwrap();
    assert!(Card::new(device, queue).is_none());
}

/// Shaders are read here without any card, so that a mistake shows on every machine.
#[test]
fn the_shaders_are_sound_and_know_every_kernel() {
    use painting::procedural::plan::Kernel;
    use wgpu::naga::{front::wgsl, valid};
    let text = include_str!("programs.wgsl");
    let module = wgsl::parse_str(text).unwrap_or_else(|e| panic!("{}", e.emit_to_string(text)));
    valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::empty())
        .validate(&module)
        .unwrap();
    let entries: Vec<_> = module
        .entry_points
        .iter()
        .map(|e| e.name.as_str())
        .collect();
    for kernel in Kernel::ALL {
        let name = super::card::entry_point(kernel);
        assert!(entries.contains(&name), "{kernel:?}");
    }
    assert_eq!(entries.len(), Kernel::ALL.len() + 1);
}
