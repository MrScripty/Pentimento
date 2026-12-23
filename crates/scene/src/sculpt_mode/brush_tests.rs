use super::brush::*;
use super::*;
use crate::OutboundUiMessages;
use pentimento_ipc::{SculptCommand, SculptFalloff, SculptTool};
use sculpting::{BrushInput, BrushPreset, PipelineConfig};

#[test]
fn autosmooth_preserves_defaults_bounds_and_customization_without_changing_grab() {
    let mut world = World::new();
    world.init_resource::<SculptState>();
    world.init_resource::<OutboundUiMessages>();
    world.insert_resource(SculptingData {
        pipeline: Some(SculptingPipeline::new(BrushPreset::push())),
        ..default()
    });
    assert_eq!(
        sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
        0.5
    );
    apply_sculpt_command(
        &mut world,
        &SculptCommand::SetTool {
            tool: SculptTool::Smooth,
        },
    );
    assert_eq!(
        sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
        0.0
    );
    apply_sculpt_command(&mut world, &SculptCommand::SetAutoSmooth { amount: 0.2 });
    for tool in [SculptTool::Push, SculptTool::Crease, SculptTool::Smooth] {
        apply_sculpt_command(&mut world, &SculptCommand::SetTool { tool });
        assert_eq!(
            sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
            0.2
        );
        assert_eq!(
            world
                .resource::<SculptingData>()
                .pipeline
                .as_ref()
                .unwrap()
                .brush_preset()
                .autosmooth,
            0.2
        );
    }
    apply_sculpt_command(
        &mut world,
        &SculptCommand::SetTool {
            tool: SculptTool::Grab,
        },
    );
    apply_sculpt_command(&mut world, &SculptCommand::SetAutoSmooth { amount: 0.9 });
    assert_eq!(world.resource::<SculptState>().brush_autosmooth, Some(0.2));
    assert_eq!(
        sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
        0.0
    );
    assert_eq!(
        world
            .resource::<SculptingData>()
            .pipeline
            .as_ref()
            .unwrap()
            .brush_preset()
            .spacing,
        0.0
    );
    apply_sculpt_command(
        &mut world,
        &SculptCommand::SetTool {
            tool: SculptTool::Push,
        },
    );
    assert_eq!(
        sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
        0.2
    );
    for (input, expected) in [
        (-2.0, 0.0),
        (2.0, 1.0),
        (f32::NAN, 1.0),
        (f32::INFINITY, 1.0),
    ] {
        apply_sculpt_command(&mut world, &SculptCommand::SetAutoSmooth { amount: input });
        assert_eq!(
            sculpt_snapshot(world.resource::<SculptState>()).autosmooth,
            expected
        );
    }
    world.resource_mut::<SculptState>().current_stroke_id = Some(13);
    apply_sculpt_command(&mut world, &SculptCommand::SetAutoSmooth { amount: 0.1 });
    assert_eq!(world.resource::<SculptState>().current_stroke_id, Some(13));
    assert_eq!(world.resource::<SculptState>().brush_autosmooth, Some(1.0));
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
        SculptCommand::SetRadius { radius: 1.2 },
        SculptCommand::SetStrength { strength: 0.25 },
        SculptCommand::SetHardness { hardness: 0.2 },
        SculptCommand::SetFalloff {
            falloff: SculptFalloff::Sharp,
        },
        SculptCommand::SetTool {
            tool: SculptTool::Grab,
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
