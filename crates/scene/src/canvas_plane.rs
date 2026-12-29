//! CanvasPlane entity and management
//!
//! A CanvasPlane is a planar surface that can be painted on.
//! It has a resolution, a unique ID, and can be selected
//! for painting. When a plane is active, the camera can be locked to it
//! using the Tab key.

use bevy::ecs::message::Message;
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, EditMode};

use crate::OutboundUiMessages;
use crate::camera::{MainCamera, OrbitCamera};
use crate::frontend_input::FrontendInputBlockState;
use crate::paint_mode::PaintMode;
use crate::painting_system::CanvasTexture;
#[cfg(feature = "selection")]
use crate::selection::{Selectable, Selected};

/// Component marking an entity as a paintable canvas plane.
///
/// A canvas is a drawing in front of the scene, not part of it: no shadows.
#[derive(Component, Clone)]
#[require(bevy::light::NotShadowCaster)]
pub struct CanvasPlane {
    /// Unique ID for this plane (used in StrokeHeader.space_id)
    pub plane_id: u32,
    /// Resolution width in pixels
    pub width: u32,
    /// Resolution height in pixels
    pub height: u32,
    /// Whether this plane is currently selected for painting
    pub active: bool,
    /// World-space width of the plane (for UV calculation)
    pub world_width: f32,
    /// World-space height of the plane (for UV calculation)
    pub world_height: f32,
    /// Camera position when paint mode was entered (for returning to paint view)
    pub paint_camera_pos: Option<Vec3>,
    /// Camera target (plane center) when paint mode was entered
    pub paint_camera_target: Option<Vec3>,
}

impl CanvasPlane {
    /// Maximum resolution for a canvas plane
    pub const MAX_RESOLUTION: u32 = painting::MAX_CANVAS_SIZE;

    /// Create a new canvas plane with the given ID, resolution, and world dimensions
    pub fn new(
        plane_id: u32,
        width: u32,
        height: u32,
        world_width: f32,
        world_height: f32,
    ) -> Self {
        Self {
            plane_id,
            width,
            height,
            active: false,
            world_width,
            world_height,
            paint_camera_pos: None,
            paint_camera_target: None,
        }
    }

    /// Return the camera to where this canvas was laid out. The view keeps
    /// turning about something as far away as before, not about the canvas.
    pub(crate) fn show_in(&self, orbit: &mut OrbitCamera) {
        let (Some(position), Some(center)) = (self.paint_camera_pos, self.paint_camera_target)
        else {
            return;
        };
        let to_canvas = (center - position).length();
        let Some(forward) = (center - position).try_normalize() else {
            return;
        };
        orbit.distance = (orbit.target - position)
            .dot(forward)
            .min(orbit.max_distance)
            .max(to_canvas);
        orbit.target = position + forward * orbit.distance;
        orbit.yaw = (-forward.x).atan2(-forward.z);
        orbit.pitch = (-forward.y).clamp(-1.0, 1.0).asin();
    }
}

/// Resource tracking the currently active canvas plane
#[derive(Resource, Default)]
pub struct ActiveCanvasPlane {
    /// The entity of the currently active canvas plane, if any
    pub entity: Option<Entity>,
    /// Whether the camera is locked to the active plane
    pub camera_locked: bool,
}

/// Resource for generating unique plane IDs
#[derive(Resource, Default)]
pub struct CanvasPlaneIdGenerator {
    next_id: u32,
}

impl CanvasPlaneIdGenerator {
    pub(crate) fn document_next_id(&self) -> u32 {
        self.next_id
    }
    pub(crate) fn from_document(next_id: u32) -> Self {
        Self { next_id }
    }
    /// Generate the next unique plane ID
    pub fn next(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

/// Message for canvas plane actions
#[derive(Message, Debug, Clone)]
pub enum CanvasPlaneEvent {
    /// Create a new canvas plane at position with given dimensions
    Create {
        position: Vec3,
        width: u32,
        height: u32,
    },
    /// Create a canvas plane in front of the camera and enter paint mode
    CreateInFrontOfCamera { width: u32, height: u32 },
    /// Select a canvas plane for painting
    Select(Entity),
    /// Deselect the current canvas plane
    Deselect,
    /// Toggle camera lock (Tab key)
    ToggleCameraLock,
}

/// Plugin for CanvasPlane entities
pub struct CanvasPlanePlugin;

impl Plugin for CanvasPlanePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActiveCanvasPlane>()
            .init_resource::<CanvasPlaneIdGenerator>()
            .add_message::<CanvasPlaneEvent>()
            .add_systems(
                Update,
                (
                    handle_canvas_plane_events,
                    handle_camera_lock_input.after(handle_canvas_plane_events),
                    update_canvas_materials,
                ),
            );

        #[cfg(feature = "selection")]
        app.add_systems(
            Update,
            sync_active_plane_with_selection.after(handle_canvas_plane_events),
        );
    }
}

pub(crate) const DEFAULT_DISTANCE: f32 = 2.;

/// Match the vertical field of view and face the rectangle's +Z toward the eye.
pub(crate) fn in_front(
    camera: &GlobalTransform,
    fov: f32,
    width: u32,
    height: u32,
    distance: f32,
) -> (Transform, Vec2, StandardMaterial) {
    let eye = camera.translation();
    let center = eye + *camera.forward() * distance;
    let h = 2. * (fov / 2.).tan() * distance;
    let size = Vec2::new(h * (width as f32 / height as f32), h);
    let mut transform = Transform::from_translation(center).looking_at(eye, Vec3::Y);
    transform.rotate_local_y(std::f32::consts::PI);
    let material = StandardMaterial {
        base_color: Color::srgba(1., 1., 1., 0.),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        double_sided: true,
        ..default()
    };
    (transform, size, material)
}

/// Handle canvas plane events (create, select, deselect, toggle camera lock)
pub(crate) fn handle_canvas_plane_events(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut events: MessageReader<CanvasPlaneEvent>,
    mut active_plane: ResMut<ActiveCanvasPlane>,
    mut id_generator: ResMut<CanvasPlaneIdGenerator>,
    mut canvas_query: Query<&mut CanvasPlane>,
    camera_query: Query<(&GlobalTransform, Option<&Projection>), With<MainCamera>>,
    mut orbit_camera_query: Query<&mut OrbitCamera>,
    mut paint_mode: ResMut<PaintMode>,
    edit_mode: Res<crate::edit_mode::EditModeState>,
    device: Option<Res<bevy::render::renderer::RenderDevice>>,
    mut outbound: ResMut<OutboundUiMessages>,
) {
    for event in events.read() {
        if paint_mode.active && paint_mode.target == pentimento_ipc::PaintTarget::DirectUv {
            outbound.send(BevyToUi::Error {
                code: "direct_uv_owns_view".into(),
                message: "Choose Canvas projection before changing its source canvas or view."
                    .into(),
            });
            continue;
        }
        // Do not create a second active brush owner or replace the sculpt UI.
        // The user must explicitly commit/leave sculpt before entering paint.
        if edit_mode.mode == EditMode::Sculpt
            && matches!(
                event,
                CanvasPlaneEvent::CreateInFrontOfCamera { .. } | CanvasPlaneEvent::ToggleCameraLock
            )
        {
            outbound.send(BevyToUi::Error {
                code: "sculpt_session_active".into(),
                message: "Exit sculpt mode with Ctrl+Tab before entering canvas paint mode.".into(),
            });
            continue;
        }
        if let CanvasPlaneEvent::Create { width, height, .. }
        | CanvasPlaneEvent::CreateInFrontOfCamera { width, height } = *event
        {
            let edge = device.as_ref().map_or(painting::MAX_CANVAS_SIZE, |d| {
                d.limits().max_texture_dimension_2d
            });
            let check = crate::graphics_limits::texture((width, height), edge).and_then(|()| {
                if id_generator.document_next_id() >= u32::MAX - 1 {
                    return Err("No canvas identifiers remain.".to_owned());
                }
                // Two tiled RGBA planes, the display image and stroke scratch.
                let tile = painting::DEFAULT_TILE_SIZE;
                let padded = |n: u32| u64::from(n.div_ceil(tile)) * u64::from(tile);
                painting::memory::room_for(padded(width) * padded(height) * 64)
                    .map_err(|e| format!("Cannot create this canvas. {e}"))
            });
            if let Err(message) = check {
                outbound.send(BevyToUi::Error {
                    code: "canvas_resources".into(),
                    message,
                });
                continue;
            }
        }
        match event {
            CanvasPlaneEvent::Create {
                position,
                width,
                height,
            } => {
                let plane_id = id_generator.next();

                // Calculate plane size based on resolution (1 unit = 100 pixels for reasonable scale)
                let scale_factor = 0.01;
                let plane_width = *width as f32 * scale_factor;
                let plane_height = *height as f32 * scale_factor;

                // Create a quad mesh for the canvas plane
                let mesh = Plane3d::default()
                    .mesh()
                    .size(plane_width, plane_height)
                    .build();

                // Placeholder material - white with some transparency to indicate paintable area
                let material = StandardMaterial {
                    base_color: Color::srgba(0.95, 0.95, 0.95, 0.9),
                    alpha_mode: AlphaMode::Blend,
                    unlit: true,
                    double_sided: true,
                    ..default()
                };

                let entity = commands
                    .spawn((
                        Mesh3d(meshes.add(mesh)),
                        MeshMaterial3d(materials.add(material)),
                        Transform::from_translation(*position),
                        CanvasPlane::new(plane_id, *width, *height, plane_width, plane_height),
                        Name::new(format!("CanvasPlane_{}", plane_id)),
                    ))
                    .id();

                #[cfg(feature = "selection")]
                commands.entity(entity).insert(Selectable {
                    id: format!("canvas_{}", plane_id),
                });

                info!(
                    "Created canvas plane {} at {:?} with resolution {}x{}",
                    plane_id, position, width, height
                );

                // Automatically select the newly created plane
                active_plane.entity = Some(entity);
                if let Ok(mut plane) = canvas_query.get_mut(entity) {
                    plane.active = true;
                }
            }
            CanvasPlaneEvent::CreateInFrontOfCamera { width, height } => {
                // Get camera position and forward direction
                let Ok((camera_transform, projection)) = camera_query.single() else {
                    warn!("No main camera found for CreateInFrontOfCamera");
                    continue;
                };

                let plane_id = id_generator.next();
                let (fov, _) = crate::camera::field_of_view(projection);
                let (transform, size, material) =
                    in_front(camera_transform, fov, *width, *height, DEFAULT_DISTANCE);
                let camera_pos = camera_transform.translation();
                let plane_pos = transform.translation;
                let (plane_width, plane_height) = (size.x, size.y);
                let mesh = Rectangle::new(plane_width, plane_height);

                // Create canvas plane with world dimensions
                let mut canvas_plane =
                    CanvasPlane::new(plane_id, *width, *height, plane_width, plane_height);
                // Store camera position for returning to paint view
                canvas_plane.paint_camera_pos = Some(camera_pos);
                canvas_plane.paint_camera_target = Some(plane_pos);

                let entity = commands
                    .spawn((
                        Mesh3d(meshes.add(mesh)),
                        MeshMaterial3d(materials.add(material)),
                        transform,
                        canvas_plane,
                        Name::new(format!("CanvasPlane_{}", plane_id)),
                    ))
                    .id();

                #[cfg(feature = "selection")]
                commands.entity(entity).insert(Selectable {
                    id: format!("canvas_{}", plane_id),
                });

                info!(
                    "Created canvas plane {} in front of camera at {:?} with resolution {}x{}",
                    plane_id, plane_pos, width, height
                );

                // Auto-select and lock camera
                active_plane.entity = Some(entity);
                active_plane.camera_locked = true;

                // Enable paint mode and notify UI
                paint_mode.active = true;
                paint_mode.target = pentimento_ipc::PaintTarget::Canvas;
                paint_mode.direct_source_entity = None;
                paint_mode.direct_source_visibility = None;
                paint_mode.direct_camera_locked = None;
                paint_mode.target_notice = None;
                outbound.send(BevyToUi::EditModeChanged {
                    mode: EditMode::Paint,
                });
                info!("Entered paint mode with camera locked");
            }
            CanvasPlaneEvent::Select(entity) => {
                // Deactivate previous plane
                if let Some(prev_entity) = active_plane.entity {
                    if let Ok(mut prev_plane) = canvas_query.get_mut(prev_entity) {
                        prev_plane.active = false;
                    }
                }

                // Activate new plane
                if let Ok(mut plane) = canvas_query.get_mut(*entity) {
                    plane.active = true;
                    active_plane.entity = Some(*entity);
                    info!("Selected canvas plane {}", plane.plane_id);
                }
            }
            CanvasPlaneEvent::Deselect => {
                // Deactivate current plane
                if let Some(prev_entity) = active_plane.entity {
                    if let Ok(mut prev_plane) = canvas_query.get_mut(prev_entity) {
                        prev_plane.active = false;
                    }
                }
                active_plane.entity = None;
                active_plane.camera_locked = false;
                info!("Deselected canvas plane");
            }
            CanvasPlaneEvent::ToggleCameraLock => {
                if let Some(plane_entity) = active_plane.entity {
                    let was_locked = active_plane.camera_locked;
                    active_plane.camera_locked = !was_locked;

                    // When unlocking, deactivate paint mode and notify UI
                    if was_locked && !active_plane.camera_locked {
                        paint_mode.active = false;
                        outbound.send(BevyToUi::EditModeChanged {
                            mode: EditMode::None,
                        });
                        info!("Camera lock disabled, exiting paint mode");
                    } else if !was_locked && active_plane.camera_locked {
                        // When locking, restore camera to paint position and activate paint mode
                        if let Ok(canvas_plane) = canvas_query.get(plane_entity) {
                            for mut orbit in orbit_camera_query.iter_mut() {
                                canvas_plane.show_in(&mut orbit);
                            }
                        }
                        paint_mode.active = true;
                        outbound.send(BevyToUi::EditModeChanged {
                            mode: EditMode::Paint,
                        });
                        info!("Camera lock enabled, entering paint mode");
                    }
                }
            }
        }
    }
}

/// Handle Tab key input to toggle camera lock when a plane is selected
///
/// Tab behavior is context-aware:
/// - In Paint mode or when no mesh is in edit mode: toggle camera lock for canvas
/// - In MeshEdit mode: handled by mesh_edit/mod.rs
fn handle_camera_lock_input(
    keys: crate::frontend_input::ModeKeys,
    active_plane: Res<ActiveCanvasPlane>,
    edit_mode: Res<crate::edit_mode::EditModeState>,
    input_blocks: Res<FrontendInputBlockState>,
    mut events: MessageWriter<CanvasPlaneEvent>,
) {
    if input_blocks.blocks_keyboard() {
        return;
    }

    // Tab key toggles camera lock when a plane is selected AND we're not in mesh edit mode
    // (mesh_edit/mod.rs handles Tab for entering/exiting mesh edit mode)
    if keys.plain_tab()
        && active_plane.entity.is_some()
        && !matches!(edit_mode.mode, EditMode::MeshEdit | EditMode::Sculpt)
    {
        events.write(CanvasPlaneEvent::ToggleCameraLock);
    }
}

/// Marker component indicating the material has been updated with the canvas texture
#[derive(Component)]
pub struct CanvasMaterialUpdated;

/// Update canvas plane materials to use the painting texture
fn update_canvas_materials(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    query: Query<
        (Entity, &CanvasTexture, &MeshMaterial3d<StandardMaterial>),
        Without<CanvasMaterialUpdated>,
    >,
) {
    for (entity, canvas_texture, mesh_material) in query.iter() {
        // Update the material to use the canvas texture
        if let Some(mut material) = materials.get_mut(&mesh_material.0) {
            material.base_color_texture = Some(canvas_texture.image_handle.clone());
            material.base_color = Color::WHITE;
            // The composite carries associated alpha, so blending must not apply it again
            material.alpha_mode = AlphaMode::Premultiplied;
            material.unlit = true;
            material.double_sided = true;

            // Mark as updated to avoid processing again
            commands.entity(entity).insert(CanvasMaterialUpdated);

            info!("Updated canvas plane material with painting texture");
        }
    }
}

/// Sync ActiveCanvasPlane with the selection system
///
/// When a canvas plane is selected (via the normal selection system),
/// update ActiveCanvasPlane to point to it. When a canvas plane is
/// deselected, clear ActiveCanvasPlane.
#[cfg(feature = "selection")]
fn sync_active_plane_with_selection(
    paint_mode: Res<PaintMode>,
    mut active_plane: ResMut<ActiveCanvasPlane>,
    added_selected: Query<Entity, (With<CanvasPlane>, Added<Selected>)>,
    mut removed_selected: RemovedComponents<Selected>,
    canvas_query: Query<Entity, With<CanvasPlane>>,
) {
    if paint_mode.active && paint_mode.target == pentimento_ipc::PaintTarget::DirectUv {
        for _ in removed_selected.read() {}
        return;
    }
    // When a canvas plane is selected, make it the active plane
    for entity in added_selected.iter() {
        active_plane.entity = Some(entity);
        active_plane.camera_locked = false; // Not locked until Tab pressed
        info!("Canvas plane selected via click, set as active plane");
    }

    // When a canvas plane is deselected, clear active plane if it matches
    for entity in removed_selected.read() {
        // Check if this entity is a canvas plane and is the active one
        if canvas_query.get(entity).is_ok() && active_plane.entity == Some(entity) {
            active_plane.entity = None;
            active_plane.camera_locked = false;
            info!("Canvas plane deselected, cleared active plane");
        }
    }
}

#[cfg(test)]
mod brush_mode_shortcut_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn queued_canvas_events_only_refuse_an_active_direct_uv_owner() {
        for active in [false, true] {
            for action in ["select", "deselect", "unlock"] {
                let mut world = World::new();
                world.init_resource::<Assets<Mesh>>();
                world.init_resource::<Assets<StandardMaterial>>();
                world.init_resource::<Messages<CanvasPlaneEvent>>();
                world.init_resource::<CanvasPlaneIdGenerator>();
                world.init_resource::<crate::EditModeState>();
                world.init_resource::<OutboundUiMessages>();
                let old = world.spawn(CanvasPlane::new(0, 8, 8, 1., 1.)).id();
                let next = world.spawn(CanvasPlane::new(1, 8, 8, 1., 1.)).id();
                world.insert_resource(PaintMode {
                    active,
                    target: pentimento_ipc::PaintTarget::DirectUv,
                    ..default()
                });
                world.insert_resource(ActiveCanvasPlane {
                    entity: Some(old),
                    camera_locked: true,
                });
                world.write_message(match action {
                    "select" => CanvasPlaneEvent::Select(next),
                    "deselect" => CanvasPlaneEvent::Deselect,
                    _ => CanvasPlaneEvent::ToggleCameraLock,
                });
                world.run_system_once(handle_canvas_plane_events).unwrap();
                let plane = world.resource::<ActiveCanvasPlane>();
                if active {
                    assert_eq!(plane.entity, Some(old));
                    assert!(plane.camera_locked);
                    assert!(
                        matches!(world.resource::<OutboundUiMessages>().messages.as_slice(), [BevyToUi::Error { code, .. }] if code == "direct_uv_owns_view")
                    );
                } else {
                    assert_eq!(
                        plane.entity,
                        match action {
                            "select" => Some(next),
                            "deselect" => None,
                            _ => Some(old),
                        }
                    );
                    assert_eq!(plane.camera_locked, action == "select");
                    assert!(!world.resource::<PaintMode>().active);
                    assert!(!world.resource::<OutboundUiMessages>().messages.iter().any(|m| matches!(m, BevyToUi::Error { code, .. } if code == "direct_uv_owns_view")));
                }
            }
        }
    }

    #[cfg(feature = "selection")]
    #[test]
    fn canvas_selection_sync_only_refuses_an_active_direct_uv_owner() {
        for active in [false, true] {
            let mut world = World::new();
            let old = world.spawn(CanvasPlane::new(0, 8, 8, 1., 1.)).id();
            let next = world
                .spawn((CanvasPlane::new(1, 8, 8, 1., 1.), Selected))
                .id();
            world.insert_resource(PaintMode {
                active,
                target: pentimento_ipc::PaintTarget::DirectUv,
                ..default()
            });
            world.insert_resource(ActiveCanvasPlane {
                entity: Some(old),
                camera_locked: true,
            });
            world
                .run_system_once(sync_active_plane_with_selection)
                .unwrap();
            assert_eq!(
                world.resource::<ActiveCanvasPlane>().entity,
                Some(if active { old } else { next })
            );
            assert_eq!(world.resource::<ActiveCanvasPlane>().camera_locked, active);
            world.clear_trackers();
            world.entity_mut(next).remove::<Selected>();
            world
                .run_system_once(sync_active_plane_with_selection)
                .unwrap();
            assert_eq!(
                world.resource::<ActiveCanvasPlane>().entity,
                if active { Some(old) } else { None }
            );
        }
    }

    #[test]
    fn canvas_paint_entry_does_not_replace_sculpt_owner() {
        for event in [
            CanvasPlaneEvent::CreateInFrontOfCamera {
                width: 32,
                height: 32,
            },
            CanvasPlaneEvent::ToggleCameraLock,
        ] {
            let mut world = World::new();
            world.init_resource::<Assets<Mesh>>();
            world.init_resource::<Assets<StandardMaterial>>();
            world.init_resource::<Messages<CanvasPlaneEvent>>();
            world.init_resource::<CanvasPlaneIdGenerator>();
            world.init_resource::<PaintMode>();
            world.init_resource::<OutboundUiMessages>();
            let entity = world.spawn_empty().id();
            world.insert_resource(ActiveCanvasPlane {
                entity: Some(entity),
                camera_locked: false,
            });
            world.insert_resource(crate::EditModeState {
                mode: EditMode::Sculpt,
                target_entity: Some(entity),
            });
            world.write_message(event);
            world.run_system_once(handle_canvas_plane_events).unwrap();
            assert!(!world.resource::<PaintMode>().active);
            assert_eq!(world.resource::<ActiveCanvasPlane>().entity, Some(entity));
            assert!(!world.resource::<ActiveCanvasPlane>().camera_locked);
            assert_eq!(world.resource::<CanvasPlaneIdGenerator>().next_id, 0);
            assert_eq!(
                world.resource::<crate::EditModeState>().mode,
                EditMode::Sculpt
            );
            assert_eq!(world.query::<&CanvasPlane>().iter(&world).count(), 0);
            assert!(matches!(
                world.resource::<OutboundUiMessages>().messages.as_slice(),
                [BevyToUi::Error { code, .. }] if code == "sculpt_session_active"
            ));
        }
    }

    #[test]
    fn modified_tab_does_not_also_toggle_canvas_lock() {
        for modifier in [Some(KeyCode::ControlLeft), Some(KeyCode::ShiftLeft), None] {
            let mut world = World::new();
            world.init_resource::<ButtonInput<KeyCode>>();
            world.init_resource::<Messages<CanvasPlaneEvent>>();
            world.init_resource::<crate::EditModeState>();
            world.init_resource::<FrontendInputBlockState>();
            world.insert_resource(ActiveCanvasPlane {
                entity: Some(Entity::PLACEHOLDER),
                camera_locked: false,
            });
            world
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::Tab);
            if let Some(key) = modifier {
                world.resource_mut::<ButtonInput<KeyCode>>().press(key);
            }
            world.run_system_once(handle_camera_lock_input).unwrap();
            let events: Vec<_> = world
                .resource_mut::<Messages<CanvasPlaneEvent>>()
                .drain()
                .collect();
            assert_eq!(events.len(), usize::from(modifier.is_none()));
        }
    }
}
