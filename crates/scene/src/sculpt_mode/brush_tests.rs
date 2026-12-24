use super::brush::*;
use super::*;
use crate::OutboundUiMessages;
use pentimento_ipc::{SculptBrushSettings, SculptCommand, SculptFalloff, SculptTool};
use sculpting::{BrushInput, PipelineConfig};

fn world_with_pipeline() -> World {
    let mut world = World::new();
    world.init_resource::<SculptState>();
    world.init_resource::<OutboundUiMessages>();
    world.insert_resource(SculptingData {
        pipeline: Some(SculptingPipeline::new(BrushPreset::push())),
        ..default()
    });
    world
}

fn settings(world: &World) -> SculptBrushSettings {
    sculpt_snapshot(world.resource::<SculptState>())
}

fn preset(world: &World) -> &BrushPreset {
    let data = world.resource::<SculptingData>();
    data.pipeline.as_ref().unwrap().brush_preset()
}

fn send(world: &mut World, commands: impl IntoIterator<Item = SculptCommand>) {
    for command in commands {
        apply_sculpt_command(world, &command);
    }
}

#[test]
fn autosmooth_keeps_tool_defaults_and_bounds_and_spares_anchored_tools() {
    let mut world = world_with_pipeline();
    let tool = |tool| SculptCommand::SetTool { tool };
    let smooth = |amount| SculptCommand::SetAutoSmooth { amount };
    assert_eq!(settings(&world).autosmooth, 0.5);
    send(&mut world, [tool(SculptTool::Smooth)]);
    assert_eq!(settings(&world).autosmooth, 0.0);
    send(&mut world, [tool(SculptTool::Crease), smooth(0.2)]);
    assert_eq!(settings(&world).autosmooth, 0.2);
    assert_eq!(preset(&world).autosmooth, 0.2);

    for anchored in [SculptTool::Grab, SculptTool::Twist] {
        send(&mut world, [tool(anchored), smooth(0.9)]);
        assert_eq!(world.resource::<SculptState>().brush_autosmooth, None);
        assert_eq!(settings(&world).autosmooth, 0.0);
        assert_eq!(preset(&world).spacing, 0.0);
    }
    send(&mut world, [tool(SculptTool::Crease)]);
    assert_eq!(settings(&world).autosmooth, 0.2);
    for (input, expected) in [(-2.0, 0.0), (2.0, 1.0), (f32::NAN, 1.0)] {
        send(&mut world, [smooth(input)]);
        assert_eq!(settings(&world).autosmooth, expected);
    }
    world.resource_mut::<SculptState>().current_stroke_id = Some(13);
    send(&mut world, [smooth(0.1)]);
    assert_eq!(world.resource::<SculptState>().current_stroke_id, Some(13));
    assert_eq!(settings(&world).autosmooth, 1.0);
}

#[test]
fn every_tool_remembers_its_own_settings_and_can_be_reset() {
    let mut world = world_with_pipeline();
    let tool = |tool| SculptCommand::SetTool { tool };
    let fresh: Vec<_> = SculptTool::SHELF
        .into_iter()
        .map(|which| {
            send(&mut world, [tool(which)]);
            assert_eq!(settings(&world).tool, which);
            settings(&world)
        })
        .collect();
    for (index, which) in SculptTool::SHELF.into_iter().enumerate() {
        send(
            &mut world,
            [
                tool(which),
                SculptCommand::SetStrength {
                    strength: 0.01 * index as f32,
                },
                SculptCommand::SetSpacing { spacing: 0.3 },
                SculptCommand::SetFalloff {
                    falloff: SculptFalloff::Sphere,
                },
            ],
        );
    }
    send(&mut world, [SculptCommand::SetRadius { radius: 1.5 }]);
    for (index, which) in SculptTool::SHELF.into_iter().enumerate() {
        send(&mut world, [tool(which)]);
        let now = settings(&world);
        assert_eq!(now.strength, 0.01 * index as f32);
        assert_eq!(now.falloff, SculptFalloff::Sphere);
        assert_eq!(now.radius, 1.5, "the radius is shared");
        send(&mut world, [SculptCommand::ResetTool]);
        let expected = SculptBrushSettings {
            radius: 1.5,
            ..fresh[index].clone()
        };
        assert_eq!(settings(&world), expected);
    }
}

#[test]
fn saved_settings_restore_exactly_and_damaged_ones_are_refused() {
    let mut world = world_with_pipeline();
    send(
        &mut world,
        [
            SculptCommand::SetTool {
                tool: SculptTool::ClayStrips,
            },
            SculptCommand::SetSpacing { spacing: 0.2 },
            SculptCommand::SetSubtract { subtract: true },
            SculptCommand::SetSymmetry {
                axes: [true, false, true],
            },
            SculptCommand::SetStabilizer { amount: 0.4 },
            SculptCommand::SetFrontFacesOnly { enabled: true },
            SculptCommand::SetPressure {
                size: true,
                strength: false,
            },
            SculptCommand::SetAlpha {
                alpha: SculptAlpha::Bark,
            },
            SculptCommand::SetDetail {
                detail: SculptDetail::Constant { size: 0.05 },
            },
            SculptCommand::SetShading {
                shading: SculptShading::Clay,
            },
            SculptCommand::SetWireframe { visible: true },
        ],
    );
    let saved = settings(&world);
    let mut project = world_with_pipeline();
    restore_saved_brush(&mut project, &saved, None, true).unwrap();
    assert_eq!(settings(&project), saved);
    let pipeline = &project.resource::<SculptingData>().pipeline;
    let pipeline = pipeline.as_ref().unwrap();
    assert_eq!(pipeline.brush_engine.symmetry, [true, false, true]);
    assert_eq!(pipeline.config.tessellation_config.target_length, 0.05);

    // A saved brush keeps its hands off the view and the object.
    let mut other = world_with_pipeline();
    restore_saved_brush(&mut other, &saved, None, false).unwrap();
    assert!(same_brush(&settings(&other), &saved));
    assert_eq!(settings(&other).shading, SculptShading::Object);
    assert_eq!(settings(&other).symmetry, [false; 3]);

    for damaged in [
        SculptBrushSettings {
            radius: f32::NAN,
            ..saved.clone()
        },
        SculptBrushSettings {
            spacing: -1.0,
            ..saved.clone()
        },
        SculptBrushSettings {
            detail: SculptDetail::Screen { pixels: 0.0 },
            ..saved.clone()
        },
    ] {
        assert!(preset_from_saved_settings(&damaged, None).is_err());
    }
}

#[test]
fn sculpt_controls_update_the_active_pipeline_and_preserve_user_settings() {
    let mut world = World::new();
    world.init_resource::<SculptState>();
    world.insert_resource(SculptingData {
        pipeline: Some(SculptingPipeline::new(BrushPreset::push())),
        ..default()
    });
    for command in [
        SculptCommand::SetTool {
            tool: SculptTool::Grab,
        },
        SculptCommand::SetRadius { radius: 1.2 },
        SculptCommand::SetStrength { strength: 0.25 },
        SculptCommand::SetHardness { hardness: 0.2 },
        SculptCommand::SetFalloff {
            falloff: SculptFalloff::Sharp,
        },
    ] {
        apply_sculpt_command(&mut world, &command);
    }
    let data = world.resource::<SculptingData>();
    let preset = data.pipeline.as_ref().unwrap().brush_preset();
    assert_eq!(preset.deformation_type, DeformationType::Grab);
    assert_eq!(preset.radius, 1.2);
    assert_eq!(preset.strength, 0.25);
    assert_eq!(preset.hardness, 0.2);
    assert_eq!(preset.falloff, FalloffCurve::Sharp);
    assert_eq!(
        preset.spacing, 0.0,
        "Grab must keep its continuous engine preset"
    );
    assert_eq!(preset.autosmooth, 0.0);
    assert_eq!(
        sculpt_snapshot(world.resource::<SculptState>()).tool,
        SculptTool::Grab
    );
}

#[test]
fn sculpt_strength_and_falloff_change_real_vertex_displacement() {
    fn displacement(strength: f32, falloff: SculptFalloff, hardness: f32) -> f32 {
        let mut world = World::new();
        world.init_resource::<SculptState>();
        world.insert_resource(SculptingData {
            pipeline: Some(SculptingPipeline::with_config(
                BrushPreset::push(),
                PipelineConfig {
                    tessellation_enabled: false,
                    ..default()
                },
            )),
            ..default()
        });
        for command in [
            SculptCommand::SetRadius { radius: 1.0 },
            SculptCommand::SetStrength { strength },
            SculptCommand::SetHardness { hardness },
            SculptCommand::SetFalloff { falloff },
            SculptCommand::SetAutoSmooth { amount: 0.0 },
        ] {
            apply_sculpt_command(&mut world, &command);
        }
        let plane: Mesh = Plane3d::new(Vec3::Y, Vec2::splat(2.))
            .mesh()
            .subdivisions(15)
            .into();
        let mut mesh = ChunkedMesh::from_bevy_mesh(&plane).unwrap();
        let mut data = world.resource_mut::<SculptingData>();
        let pipeline = data.pipeline.as_mut().unwrap();
        let press = BrushInput {
            position: Vec3::ZERO,
            normal: Vec3::Y,
            pressure: 1.,
            timestamp_ms: 0,
        };
        pipeline.begin_stroke(1, press);
        pipeline.process_input(press, &mut mesh);
        mesh.raycast(Vec3::new(0.75, 5., 0.), Vec3::NEG_Y)
            .unwrap()
            .position
            .y
    }
    assert!(
        displacement(1.0, SculptFalloff::Linear, 0.0)
            > displacement(0.2, SculptFalloff::Linear, 0.0)
    );
    assert!(
        displacement(1.0, SculptFalloff::Linear, 0.0)
            > displacement(1.0, SculptFalloff::Sharp, 0.0)
    );
    assert!(
        displacement(1.0, SculptFalloff::Sharp, 0.9) > displacement(1.0, SculptFalloff::Sharp, 0.0)
    );
}
