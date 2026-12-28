//! Blender-style camera controller
//!
//! Controls:
//! - Middle mouse drag: Orbit around target
//! - Shift + Middle mouse drag: Pan
//! - Scroll wheel: Dolly (zoom)

use bevy::input::mouse::{MouseButton, MouseMotion, MouseScrollUnit, MouseWheel};
use bevy::prelude::*;

use crate::canvas_plane::ActiveCanvasPlane;
use crate::frontend_input::FrontendInputBlockState;
use crate::gizmo::GizmoState;

/// Marker component for the main camera
#[derive(Component)]
pub struct MainCamera;

/// Parts of the view that a running tool needs for itself.
#[derive(Resource, Default, Clone, Copy)]
pub(crate) struct ViewHold {
    /// The camera stays where it is.
    pub view: bool,
    /// The wheel changes a number of the tool.
    pub wheel: bool,
    /// Keys belong to the tool.
    pub keys: bool,
}

/// Camera orbit controller state
#[derive(Component)]
pub struct OrbitCamera {
    /// Point the camera orbits around
    pub target: Vec3,
    /// Distance from target
    pub distance: f32,
    /// Horizontal angle (yaw) in radians
    pub yaw: f32,
    /// Vertical angle (pitch) in radians
    pub pitch: f32,
    /// Orbit sensitivity (radians per pixel)
    pub orbit_sensitivity: f32,
    /// Pan sensitivity (units per pixel, scaled by distance)
    pub pan_sensitivity: f32,
    /// Zoom sensitivity (distance units per scroll line)
    pub zoom_sensitivity: f32,
    /// Minimum distance from target
    pub min_distance: f32,
    /// Maximum distance from target
    pub max_distance: f32,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        // Default position: (5, 5, 5) looking at origin
        // distance = sqrt(5^2 + 5^2 + 5^2) = sqrt(75) ≈ 8.66
        // yaw = atan2(5, 5) = 45 degrees = PI/4
        // pitch = asin(5 / 8.66) ≈ 35.26 degrees ≈ 0.615 radians
        Self {
            target: Vec3::ZERO,
            distance: 8.66,
            yaw: std::f32::consts::FRAC_PI_4,
            pitch: 0.615,
            orbit_sensitivity: 0.005,
            pan_sensitivity: 0.002,
            zoom_sensitivity: 1.0,
            min_distance: 0.5,
            max_distance: 200.0,
        }
    }
}

impl OrbitCamera {
    /// Calculate camera position from orbit parameters
    pub fn calculate_position(&self) -> Vec3 {
        // Spherical to Cartesian conversion
        // Note: pitch is angle from horizontal, yaw is angle around Y axis
        let horizontal_distance = self.distance * self.pitch.cos();
        let y = self.distance * self.pitch.sin();
        let x = horizontal_distance * self.yaw.sin();
        let z = horizontal_distance * self.yaw.cos();

        self.target + Vec3::new(x, y, z)
    }

    /// Match the menu and mouse wheel, keeping a continuous trackpad gesture
    /// proportional to its travel even when the OS reports it in pixels.
    pub(crate) fn zoom(&mut self, lines: f32) {
        if lines.is_finite() {
            let amount = lines * self.zoom_sensitivity * (self.distance * 0.1);
            self.distance = (self.distance - amount).clamp(self.min_distance, self.max_distance);
        }
    }

    /// Reset to default view
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Plugin for Blender-style camera controls
pub struct CameraControllerPlugin;

impl Plugin for CameraControllerPlugin {
    fn build(&self, app: &mut App) {
        // Order systems to avoid MessageReader conflicts:
        // orbit and pan both read MouseMotion, so they must run sequentially
        app.add_systems(
            Update,
            (
                camera_orbit_system,
                camera_pan_system.after(camera_orbit_system),
                camera_zoom_system,
                camera_frame_shortcut,
                update_camera_transform
                    .after(camera_orbit_system)
                    .after(camera_pan_system)
                    .after(camera_zoom_system)
                    .after(camera_frame_shortcut),
            ),
        );
    }
}

/// Handle orbit (middle mouse drag without shift)
fn camera_orbit_system(
    mouse_button: Res<ButtonInput<MouseButton>>,
    key_input: Res<ButtonInput<KeyCode>>,
    mut motion_events: MessageReader<MouseMotion>,
    mut camera_query: Query<&mut OrbitCamera>,
    active_plane: Res<ActiveCanvasPlane>,
    gizmo_state: Res<GizmoState>,
    input_blocks: Res<FrontendInputBlockState>,
    hold: Option<Res<ViewHold>>,
) {
    if input_blocks.blocks_pointer() {
        motion_events.clear();
        return;
    }

    // Don't allow camera movement when locked to a canvas plane
    if active_plane.camera_locked {
        motion_events.clear();
        return;
    }

    // Don't allow camera movement when gizmo is being manipulated
    if gizmo_state.is_active || hold.is_some_and(|hold| hold.view) {
        motion_events.clear();
        return;
    }

    // Only orbit on middle mouse without shift
    if !mouse_button.pressed(MouseButton::Middle) {
        motion_events.clear();
        return;
    }

    let shift_held =
        key_input.pressed(KeyCode::ShiftLeft) || key_input.pressed(KeyCode::ShiftRight);

    if shift_held {
        motion_events.clear();
        return; // Pan mode, not orbit
    }

    let mut delta = Vec2::ZERO;
    for event in motion_events.read() {
        delta += event.delta;
    }

    if delta == Vec2::ZERO {
        return;
    }

    for mut orbit in camera_query.iter_mut() {
        // Horizontal movement rotates around Y axis (yaw)
        orbit.yaw -= delta.x * orbit.orbit_sensitivity;

        // Vertical movement changes pitch (elevation)
        orbit.pitch -= delta.y * orbit.orbit_sensitivity;

        // Clamp pitch to prevent flipping (just below straight up/down)
        orbit.pitch = orbit.pitch.clamp(-1.5, 1.5);
    }
}

/// Handle pan (shift + middle mouse drag)
fn camera_pan_system(
    mouse_button: Res<ButtonInput<MouseButton>>,
    key_input: Res<ButtonInput<KeyCode>>,
    mut motion_events: MessageReader<MouseMotion>,
    mut camera_query: Query<(
        &mut OrbitCamera,
        &Transform,
        Option<&Camera>,
        Option<&Projection>,
    )>,
    gizmo_state: Res<GizmoState>,
    input_blocks: Res<FrontendInputBlockState>,
    hold: Option<Res<ViewHold>>,
) {
    if input_blocks.blocks_pointer() {
        motion_events.clear();
        return;
    }

    // Canvas view locks orbit only; panning remains available for detailed painting.

    // Don't allow camera movement when gizmo is being manipulated
    if gizmo_state.is_active || hold.is_some_and(|hold| hold.view) {
        motion_events.clear();
        return;
    }

    if !mouse_button.pressed(MouseButton::Middle) {
        motion_events.clear();
        return;
    }

    let shift_held =
        key_input.pressed(KeyCode::ShiftLeft) || key_input.pressed(KeyCode::ShiftRight);

    if !shift_held {
        motion_events.clear();
        return; // Orbit mode, not pan
    }

    let mut delta = Vec2::ZERO;
    for event in motion_events.read() {
        delta += event.delta;
    }

    if delta == Vec2::ZERO {
        return;
    }

    for (mut orbit, transform, camera, projection) in camera_query.iter_mut() {
        // Pan in camera's local XY plane
        let right = transform.rotation * Vec3::X;
        let up = transform.rotation * Vec3::Y;

        // What the camera turns about stays under the pointer.
        let height = camera
            .and_then(|c| c.physical_viewport_size())
            .map_or(0.0, |size| size.y as f32);
        let pan_scale = if height > 0.0 {
            2.0 * (field_of_view(projection).0 * 0.5).tan() * orbit.distance / height
        } else {
            orbit.pan_sensitivity * orbit.distance
        };

        // Move target (negative to feel like dragging the scene)
        let pan_offset = (-right * delta.x + up * delta.y) * pan_scale;
        orbit.target += pan_offset;
    }
}

/// Winit reports physical pixels on a trackpad and in browsers. One 100 CSS
/// pixel wheel notch should match the two-line step of the View menu.
pub(crate) fn wheel_lines(unit: MouseScrollUnit, y: f32, scale: f32) -> f32 {
    if !y.is_finite() {
        return 0.;
    }
    match unit {
        MouseScrollUnit::Line => y,
        MouseScrollUnit::Pixel if scale.is_finite() && scale > 0. => y / scale / 50.,
        MouseScrollUnit::Pixel => 0.,
    }
}

/// Handle zoom (scroll wheel)
fn camera_zoom_system(
    windows: Query<&Window>,
    mut scroll_events: MessageReader<MouseWheel>,
    mut camera_query: Query<&mut OrbitCamera>,
    gizmo_state: Res<GizmoState>,
    input_blocks: Res<FrontendInputBlockState>,
    hold: Option<Res<ViewHold>>,
) {
    if input_blocks.blocks_pointer() {
        scroll_events.clear();
        return;
    }

    // Zooming preserves the canvas view orientation.

    // Don't allow camera movement when gizmo is being manipulated
    if gizmo_state.is_active || hold.is_some_and(|hold| hold.wheel) {
        scroll_events.clear();
        return;
    }

    let mut scroll_delta = 0.0;
    for event in scroll_events.read() {
        let scale = windows.get(event.window).map_or(1., Window::scale_factor);
        scroll_delta += wheel_lines(event.unit, event.y, scale);
    }

    if scroll_delta == 0.0 {
        return;
    }

    for mut orbit in camera_query.iter_mut() {
        orbit.zoom(scroll_delta);
    }
}

/// Vertical field of view, and width over height.
pub(crate) fn field_of_view(projection: Option<&Projection>) -> (f32, f32) {
    match projection {
        Some(Projection::Perspective(p)) => (p.fov, p.aspect_ratio),
        _ => (std::f32::consts::FRAC_PI_4, 1.0),
    }
}

/// Standalone scene hosts can use Period without installing an editor.
/// Once an editor reports its layout, its widgets decide whether the key
/// belongs to a number or to the view and send CameraCommand::Frame.
fn camera_frame_shortcut(world: &mut World) {
    if world
        .get_resource::<crate::FrontendUiLayout>()
        .is_some_and(|layout| layout.received)
    {
        return;
    }
    let pressed = world
        .get_resource::<ButtonInput<KeyCode>>()
        .is_some_and(|keys| keys.any_just_pressed([KeyCode::Period, KeyCode::NumpadDecimal]));
    let blocked = world
        .get_resource::<FrontendInputBlockState>()
        .is_some_and(|blocks| blocks.blocks_keyboard());
    let held = world
        .get_resource::<ViewHold>()
        .is_some_and(|hold| hold.keys);
    if pressed && !blocked && !held {
        frame_object(world);
    }
}

/// Bring what is being worked on into full view, seen from the same side: the
/// object sculpted, edited or painted, else the selection, else every object.
pub fn frame_object(world: &mut World) {
    if world
        .get_resource::<ActiveCanvasPlane>()
        .is_some_and(|canvas| canvas.camera_locked)
    {
        // A canvas is painted from its own view.
        return;
    }
    let Some((center, radius)) = objects_to_frame(world)
        .into_iter()
        .find_map(|objects| bounding_sphere(world, &objects))
    else {
        return;
    };
    let mut cameras =
        world.query_filtered::<(&mut OrbitCamera, Option<&Projection>), With<MainCamera>>();
    for (mut orbit, projection) in cameras.iter_mut(world) {
        let (vertical, aspect) = field_of_view(projection);
        let half = (vertical * 0.5).tan() * aspect.clamp(0.1, 1.0);
        // Leave room for the panels along the edges.
        let distance = 1.35 * radius.max(1.0e-3) / half.atan().sin();
        orbit.target = center;
        orbit.distance = distance.clamp(orbit.min_distance, orbit.max_distance);
    }
}

/// What to frame, most specific first.
fn objects_to_frame(world: &mut World) -> Vec<Vec<Entity>> {
    let edited = world
        .get_resource::<crate::EditModeState>()
        .and_then(|mode| mode.target_entity);
    let painted = world
        .get_resource::<crate::PaintMode>()
        .filter(|paint| paint.active)
        .and_then(|paint| paint.direct_target);
    let mut choices: Vec<Vec<Entity>> = edited.or(painted).map(|e| vec![e]).into_iter().collect();
    #[cfg(feature = "selection")]
    {
        let mut selected = world.query_filtered::<Entity, With<crate::Selected>>();
        choices.push(selected.iter(world).collect());
        let mut all = world
            .query_filtered::<Entity, (With<crate::Selectable>, Without<crate::CanvasPlane>)>();
        choices.push(all.iter(world).collect());
    }
    choices
}

/// Bounds of objects and of the parts that show them while they are sculpted.
fn bounding_sphere(world: &World, objects: &[Entity]) -> Option<(Vec3, f32)> {
    let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    let mut open = objects.to_vec();
    while let Some(entity) = open.pop() {
        if let Some(children) = world.get::<Children>(entity) {
            open.extend(children.iter());
        }
        let (Some(bounds), Some(transform)) = (
            world.get::<bevy::camera::primitives::Aabb>(entity),
            world.get::<GlobalTransform>(entity),
        ) else {
            continue;
        };
        for corner in 0..8 {
            let sign = Vec3::new(
                if corner & 1 == 0 { -1.0 } else { 1.0 },
                if corner & 2 == 0 { -1.0 } else { 1.0 },
                if corner & 4 == 0 { -1.0 } else { 1.0 },
            );
            let local = Vec3::from(bounds.center) + Vec3::from(bounds.half_extents) * sign;
            let corner = transform.transform_point(local);
            low = low.min(corner);
            high = high.max(corner);
        }
    }
    (low.is_finite() && high.is_finite()).then(|| ((low + high) * 0.5, (high - low).length() * 0.5))
}

/// Update camera transform from orbit state
fn update_camera_transform(
    mut camera_query: Query<(&OrbitCamera, &mut Transform), With<MainCamera>>,
) {
    for (orbit, mut transform) in camera_query.iter_mut() {
        let position = orbit.calculate_position();
        *transform = Transform::from_translation(position).looking_at(orbit.target, Vec3::Y);
    }
}

#[cfg(all(test, feature = "selection"))]
mod frame_tests {
    use super::*;
    use bevy::camera::primitives::Aabb;

    #[test]
    fn a_wheel_notch_matches_menu_zoom_at_different_pixel_densities() {
        use MouseScrollUnit::{Line, Pixel};
        for (unit, y, scale) in [(Line, 2., 1.), (Pixel, 100., 1.), (Pixel, 200., 2.)] {
            let mut camera = OrbitCamera::default();
            camera.zoom(wheel_lines(unit, y, scale));
            assert!((camera.distance - 6.928).abs() < 0.0001);
        }
        assert_eq!(wheel_lines(Pixel, 15., 1.5), 0.2);
        assert_eq!(wheel_lines(Pixel, f32::NAN, 1.), 0.);
    }

    #[test]
    fn framing_shows_the_object_being_worked_on() {
        let mut world = World::new();
        world.init_resource::<ActiveCanvasPlane>();
        world.init_resource::<crate::EditModeState>();
        world.spawn((MainCamera, OrbitCamera::default()));
        let mut object = |x: f32, size: f32| {
            world
                .spawn((
                    crate::Selectable { id: x.to_string() },
                    Aabb {
                        center: Vec3::ZERO.into(),
                        half_extents: Vec3::splat(size).into(),
                    },
                    GlobalTransform::from_translation(Vec3::X * x),
                ))
                .id()
        };
        let (small, large) = (object(-4.0, 0.5), object(6.0, 2.0));
        let view = |world: &mut World| {
            frame_object(world);
            let orbit = world.query::<&OrbitCamera>().single(world).unwrap();
            (orbit.target, orbit.distance, orbit.yaw)
        };
        let yaw = OrbitCamera::default().yaw;
        // Everything, from the left side of one to the right side of the other.
        let (center, all, _) = view(&mut world);
        assert!(center.distance(Vec3::X * 1.75) < 1e-3, "{center}");
        world.entity_mut(large).insert(crate::Selected);
        let (center, one, _) = view(&mut world);
        assert!(center.distance(Vec3::X * 6.0) < 1e-3 && one < all);
        world.resource_mut::<crate::EditModeState>().target_entity = Some(small);
        let (center, near, turned) = view(&mut world);
        assert!(center.distance(Vec3::X * -4.0) < 1e-3 && near < one);
        assert_eq!(turned, yaw, "seen from the same side");
        // The corners stay inside a view of 45 degrees.
        assert!(near * (std::f32::consts::FRAC_PI_8).sin() > 0.5 * 3.0_f32.sqrt());
        world.resource_mut::<ActiveCanvasPlane>().camera_locked = true;
        world.resource_mut::<crate::EditModeState>().target_entity = None;
        assert_eq!(view(&mut world).0, center, "the canvas keeps its view");
    }
}
