//! egui frontend integration for Pentimento.

mod ipc_handler;
mod render;
mod resources;

use bevy::camera::{CameraOutputMode, visibility::RenderLayers};
use bevy::prelude::*;
use bevy::render::render_resource::BlendState;
use bevy_egui::input::EguiWantsInput;
use bevy_egui::{
    EguiGlobalSettings, EguiInput, EguiInputSet, EguiInputSystemSettings, EguiPlugin,
    EguiPostUpdateSet, EguiPreUpdateSet, EguiPrimaryContextPass, PrimaryEguiContext,
};
use pentimento_scene::FrontendInputBlockState;

use ipc_handler::sync_bevy_messages;
use render::render_egui_ui;
use resources::EguiFrontendState;

use crate::render::ui_commands::dispatch_ui_commands;

pub struct EguiRenderPlugin;

impl Plugin for EguiRenderPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(EguiPlugin::default())
            .insert_resource(EguiGlobalSettings {
                auto_create_primary_context: false,
                input_system_settings: EguiInputSystemSettings {
                    run_write_keyboard_input_messages_system: false,
                    ..default()
                },
                ..default()
            })
            .add_systems(
                PreUpdate,
                crate::input::egui_keyboard::send
                    .after(bevy::input::InputSystems)
                    .in_set(EguiInputSet::ReadBevyMessages),
            )
            .init_resource::<EguiFrontendState>()
            .add_systems(
                PreUpdate,
                prepare_input
                    .after(EguiPreUpdateSet::ProcessInput)
                    .before(EguiPreUpdateSet::BeginPass),
            )
            .add_systems(Startup, setup_egui_overlay_camera)
            .add_systems(
                EguiPrimaryContextPass,
                (
                    sync_bevy_messages,
                    render_egui_ui,
                    drain_pending_egui_commands,
                )
                    .chain(),
            )
            .add_systems(
                PostUpdate,
                sync_egui_input_blocks.after(EguiPostUpdateSet::ProcessOutput),
            );

        info!("Render plugin initialized with egui");
    }
}

fn prepare_input(
    mut frontend: ResMut<EguiFrontendState>,
    mut input: Query<&mut EguiInput, With<PrimaryEguiContext>>,
) {
    if let Ok(mut input) = input.single_mut() {
        frontend.runtime.prepare_input(&mut input);
    }
}

fn setup_egui_overlay_camera(mut commands: Commands) {
    commands.spawn((
        PrimaryEguiContext,
        Camera2d,
        RenderLayers::none(),
        Camera {
            order: 100,
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::ALPHA_BLENDING),
                clear_color: bevy::camera::ClearColorConfig::None,
            },
            clear_color: bevy::camera::ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
    ));
}

fn drain_pending_egui_commands(world: &mut World) {
    let commands = {
        let Some(mut frontend) = world.get_resource_mut::<EguiFrontendState>() else {
            return;
        };

        if frontend.pending_commands.is_empty() {
            return;
        }

        std::mem::take(&mut frontend.pending_commands)
    };

    dispatch_ui_commands(world, commands);
}

fn sync_egui_input_blocks(
    egui_wants_input: Res<EguiWantsInput>,
    mut input_blocks: ResMut<FrontendInputBlockState>,
    frontend: Res<EguiFrontendState>,
) {
    let modal = frontend.runtime.modal_open();
    input_blocks.block_pointer = modal || egui_wants_input.wants_any_pointer_input();
    input_blocks.block_keyboard = modal || egui_wants_input.wants_any_keyboard_input();
}
