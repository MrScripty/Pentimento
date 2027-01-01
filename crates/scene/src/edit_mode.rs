//! Edit mode state management
//!
//! Tracks whether the user is in a special editing mode (paint, sculpt, etc.)
//! and coordinates between UI and backend state.

#[cfg(feature = "selection")]
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::message::Message;
use bevy::prelude::*;
use pentimento_ipc::EditMode;

/// Resource tracking the current edit mode
#[derive(Resource, Default)]
pub struct EditModeState {
    /// Current edit mode
    pub mode: EditMode,
    /// Entity being edited (e.g., canvas plane in paint mode)
    pub target_entity: Option<Entity>,
}

/// The pieces that an object displaced by its painted height is shown with.
#[cfg(all(feature = "mesh_painting", feature = "selection"))]
pub(crate) type ShownHeight = Option<&'static crate::painted_height::Displaced>;
#[cfg(all(not(feature = "mesh_painting"), feature = "selection"))]
pub(crate) type ShownHeight = ();

/// The layers in which an object is seen. A mode that hides it to show its geometry in
/// its own way asks for them first, and any displaced pieces are removed.
#[cfg(all(feature = "mesh_painting", feature = "selection"))]
pub(crate) fn layers_of(
    object: Entity,
    layers: Option<&RenderLayers>,
    height: Option<&crate::painted_height::Displaced>,
    commands: &mut Commands,
) -> Option<RenderLayers> {
    match height {
        Some(height) => height.give_way(object, commands),
        None => layers.cloned(),
    }
}
#[cfg(all(not(feature = "mesh_painting"), feature = "selection"))]
pub(crate) fn layers_of(
    _: Entity,
    layers: Option<&RenderLayers>,
    _: (),
    _: &mut Commands,
) -> Option<RenderLayers> {
    layers.cloned()
}

/// The layers in which an object is seen, for a mode that does not hide it yet.
#[cfg(all(feature = "mesh_painting", feature = "selection"))]
pub(crate) fn layers_seen(
    layers: Option<&RenderLayers>,
    height: Option<&crate::painted_height::Displaced>,
) -> Option<RenderLayers> {
    match height {
        Some(height) => height.layers().cloned(),
        None => layers.cloned(),
    }
}
#[cfg(all(not(feature = "mesh_painting"), feature = "selection"))]
pub(crate) fn layers_seen(layers: Option<&RenderLayers>, _: ()) -> Option<RenderLayers> {
    layers.cloned()
}

/// Message for edit mode changes (internal)
#[derive(Message, Debug, Clone)]
pub enum EditModeEvent {
    /// Enter a specific edit mode
    Enter {
        mode: EditMode,
        target: Option<Entity>,
    },
    /// Exit current edit mode
    Exit,
}

pub struct EditModePlugin;

impl Plugin for EditModePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EditModeState>()
            .add_message::<EditModeEvent>()
            .init_resource::<ModeRequest>()
            .add_systems(
                Update,
                (
                    handle_edit_mode_events.before(apply_mode_request),
                    apply_mode_request.before(crate::paint_mode::handle_paint_mode_toggle),
                    // A stroke can arrive on the very update that finishes a
                    // mode switch. Both input routes need the same receiver.
                    choose_initial_paint_target
                        .after(apply_mode_request)
                        .after(crate::paint_mode::handle_paint_mode_toggle)
                        .before(crate::paint_mode::handle_paint_input),
                ),
            );
    }
}

/// Handle edit mode transitions
fn handle_edit_mode_events(
    mut events: MessageReader<EditModeEvent>,
    mut state: ResMut<EditModeState>,
    // TODO: Add sender for BevyToUi messages when IPC is wired up
) {
    for event in events.read() {
        match event {
            EditModeEvent::Enter { mode, target } => {
                state.mode = *mode;
                state.target_entity = *target;
                info!("Entered {:?} mode", mode);
                // TODO: Send BevyToUi::EditModeChanged to UI
            }
            EditModeEvent::Exit => {
                info!("Exited {:?} mode", state.mode);
                state.mode = EditMode::None;
                state.target_entity = None;
                // TODO: Send BevyToUi::EditModeChanged to UI
            }
        }
    }
}

/// Mode chosen in a UI, applied once the current mode has closed its session.
#[derive(Resource, Default)]
struct ModeRequest {
    mode: Option<EditMode>,
    waited: u8,
}

/// Frames allowed for the current mode to finish before a request is dropped.
const MODE_CHANGE_FRAMES: u8 = 8;

/// The mode the user is working in, combining the separate session owners.
pub(crate) fn current(world: &World) -> EditMode {
    #[cfg(feature = "sculpting")]
    if world
        .get_resource::<crate::SculptState>()
        .is_some_and(|s| s.active)
        || crate::sculpt_mode::is_opening(world)
    {
        return EditMode::Sculpt;
    }
    if world
        .get_resource::<crate::PaintMode>()
        .is_some_and(|p| p.active)
    {
        return EditMode::Paint;
    }
    world
        .get_resource::<EditModeState>()
        .map_or(EditMode::None, |s| s.mode)
}

/// Whether a large object is on its way into a mode or out of it. It looks as before
/// until it changes sides within a single frame.
#[cfg_attr(
    not(any(feature = "sculpting", feature = "mesh_editing")),
    allow(unused)
)]
pub(crate) fn is_between(world: &World) -> bool {
    #[cfg(feature = "sculpting")]
    if crate::sculpt_mode::is_changing(world) {
        return true;
    }
    #[cfg(feature = "mesh_editing")]
    if crate::mesh_edit::is_writing(world) {
        return true;
    }
    false
}

/// Whether a mode was chosen that did not begin yet.
#[cfg(feature = "sculpting")]
pub(crate) fn is_requested(world: &World) -> bool {
    let request = world.get_resource::<ModeRequest>();
    request.is_some_and(|request| request.mode.is_some())
}

pub(crate) fn request(world: &mut World, mode: EditMode) {
    #[cfg(feature = "sculpting")]
    let sculpting = world
        .get_resource::<crate::sculpt_mode::SculptingData>()
        .and_then(|d| d.pipeline.as_ref())
        .is_some_and(|p| p.is_stroke_active());
    #[cfg(not(feature = "sculpting"))]
    let sculpting = false;
    if sculpting || crate::brush_presets::active(world) {
        reject(
            world,
            "Finish or cancel the current stroke before changing modes.",
        );
        return;
    }
    world.insert_resource(ModeRequest {
        mode: Some(mode),
        waited: 0,
    });
}

fn reject(world: &mut World, message: &str) {
    if let Some(mut outbound) = world.get_resource_mut::<crate::OutboundUiMessages>() {
        outbound.send(pentimento_ipc::BevyToUi::Error {
            code: "mode_change_rejected".into(),
            message: message.into(),
        });
    }
}

fn apply_mode_request(world: &mut World) {
    let Some(wanted) = world.resource::<ModeRequest>().mode else {
        return;
    };
    #[cfg(feature = "sculpting")]
    if crate::sculpt_mode::is_leaving(world) {
        // A large object takes longer than a request may wait.
        return;
    }
    #[cfg(feature = "sculpting")]
    if wanted != EditMode::Sculpt && crate::sculpt_mode::is_opening(world) {
        crate::sculpt_mode::stop_opening(world);
    }
    #[cfg(feature = "mesh_editing")]
    if crate::mesh_edit::is_writing(world) {
        // Leaving a large object takes as long as it takes.
        return;
    }
    let now = current(world);
    let mut state = world.resource_mut::<ModeRequest>();
    if now == wanted {
        state.mode = None;
        return;
    }
    if state.waited > MODE_CHANGE_FRAMES && now != EditMode::None {
        state.mode = None;
        reject(
            world,
            "The current edit session did not close. Finish the active operation and try again.",
        );
        return;
    }
    let first = state.waited == 0;
    state.waited += 1;
    if now != EditMode::None {
        if first {
            leave(world, now);
        }
        return;
    }
    world.resource_mut::<ModeRequest>().mode = None;
    match wanted {
        EditMode::None => {}
        EditMode::Paint => set_paint_active(world, true),
        EditMode::Render => {
            #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
            set_page(world, EditMode::Render);
            #[cfg(not(all(feature = "atmosphere", not(target_arch = "wasm32"))))]
            reject(world, "This build has no Render page.");
        }
        EditMode::Sculpt | EditMode::MeshEdit => {
            if let Err(message) = enter_mesh_mode(world, wanted) {
                reject(world, &message);
            }
        }
    }
}

/// End painting because another mode takes over the object.
#[cfg(feature = "mesh_editing")]
pub(crate) fn stop_painting(world: &mut World) {
    let painting = world.get_resource::<crate::PaintMode>();
    if painting.is_some_and(|paint| paint.active) {
        set_paint_active(world, false);
    }
}

fn set_paint_active(world: &mut World, active: bool) {
    let Some(mut paint) = world.get_resource_mut::<crate::PaintMode>() else {
        return;
    };
    paint.active = active;
    paint.sample_color = false;
    if !active && let Some(mut canvas) = world.get_resource_mut::<crate::ActiveCanvasPlane>() {
        // The locked painting view belongs to the mode being left.
        canvas.camera_locked = false;
    }
    if let Some(mut outbound) = world.get_resource_mut::<crate::OutboundUiMessages>() {
        outbound.send(pentimento_ipc::BevyToUi::EditModeChanged {
            mode: if active {
                EditMode::Paint
            } else {
                EditMode::None
            },
        });
    }
}

/// Enter or leave a page that opens no session of its own.
#[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
fn set_page(world: &mut World, mode: EditMode) {
    world.resource_mut::<EditModeState>().mode = mode;
    if let Some(mut outbound) = world.get_resource_mut::<crate::OutboundUiMessages>() {
        outbound.send(pentimento_ipc::BevyToUi::EditModeChanged { mode });
    }
}

fn leave(world: &mut World, mode: EditMode) {
    match mode {
        EditMode::Paint => set_paint_active(world, false),
        #[cfg(all(feature = "atmosphere", not(target_arch = "wasm32")))]
        EditMode::Render => set_page(world, EditMode::None),
        #[cfg(feature = "sculpting")]
        EditMode::Sculpt => {
            world.write_message(crate::SculptEvent::Exit);
        }
        #[cfg(feature = "mesh_editing")]
        EditMode::MeshEdit => {
            world.write_message(crate::MeshEditEvent::Exit);
        }
        _ => {}
    }
}

/// Sculpting and mesh editing work on one object: the selected one, the one last
/// painted, or the one nearest to the middle of the view.
#[cfg(any(feature = "sculpting", feature = "mesh_editing"))]
fn mesh_to_edit(world: &mut World) -> Result<Entity, String> {
    let selected: Vec<_> = world
        .query_filtered::<Entity, (
            With<crate::Selected>,
            With<Mesh3d>,
            Without<crate::CanvasPlane>,
        )>()
        .iter(world)
        .collect();
    match selected[..] {
        [entity] => return Ok(entity),
        [] => {}
        _ => return Err("Select only one object to edit its shape.".into()),
    }
    let objects: Vec<_> = world
        .query_filtered::<Entity, (
            With<crate::Selectable>,
            With<Mesh3d>,
            Without<crate::CanvasPlane>,
        )>()
        .iter(world)
        .collect();
    if let Some(painted) = world
        .get_resource::<crate::PaintMode>()
        .and_then(|p| p.direct_target)
        .filter(|e| objects.contains(e))
    {
        return Ok(painted);
    }
    match objects[..] {
        [entity] => Ok(entity),
        [] => Err("Add an object to the scene first.".into()),
        _ => nearest_to_view_center(world, &objects)
            .ok_or_else(|| "Click an object to select it, then choose this mode again.".into()),
    }
}

#[cfg(any(feature = "sculpting", feature = "mesh_editing"))]
fn nearest_to_view_center(world: &mut World, objects: &[Entity]) -> Option<Entity> {
    let view = *world
        .query_filtered::<&GlobalTransform, With<crate::MainCamera>>()
        .single(world)
        .ok()?;
    objects
        .iter()
        .filter_map(|&entity| {
            let offset = world.get::<GlobalTransform>(entity)?.translation() - view.translation();
            let ahead = offset.normalize_or_zero().dot(*view.forward());
            (ahead > 0.0).then_some((entity, ahead))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(entity, _)| entity)
}

fn enter_mesh_mode(world: &mut World, mode: EditMode) -> Result<(), String> {
    #[cfg(feature = "sculpting")]
    if mode == EditMode::Sculpt {
        let entity = mesh_to_edit(world)?;
        world.write_message(crate::SculptEvent::Enter { entity });
        return Ok(());
    }
    #[cfg(feature = "mesh_editing")]
    if mode == EditMode::MeshEdit {
        let entity = mesh_to_edit(world)?;
        world.write_message(crate::MeshEditEvent::Enter { entity });
        return Ok(());
    }
    let _ = (world, mode);
    Err("This editing mode is unavailable in this build.".into())
}

/// Paint mode opens ready to use: on the canvas when its view is open, otherwise
/// directly on the objects in the scene. An object selected since the last time comes
/// before the one that was painted last.
pub(crate) fn choose_initial_paint_target(
    world: &mut World,
    mut was_active: Local<bool>,
    #[cfg(all(feature = "mesh_painting", feature = "selection"))] mut selected: Local<Vec<Entity>>,
) {
    let active = world
        .get_resource::<crate::PaintMode>()
        .is_some_and(|p| p.active);
    let before = std::mem::replace(&mut *was_active, active);
    let entered = active && !before;
    let has_canvas = world
        .get_resource::<crate::ActiveCanvasPlane>()
        .is_some_and(|a| a.entity.is_some());
    #[cfg(all(feature = "mesh_painting", feature = "selection"))]
    if entered {
        let mut now: Vec<Entity> = world
            .query_filtered::<Entity, With<crate::Selected>>()
            .iter(world)
            .collect();
        now.sort_unstable();
        let eligible = |e: &Entity| crate::paint_receivers::eligible(world, *e);
        if now != *selected && now.iter().any(eligible) {
            world.resource_mut::<crate::PaintMode>().direct_target = None;
        }
        *selected = now;
    }
    #[cfg(feature = "mesh_painting")]
    if entered
        && !has_canvas
        && !crate::direct_uv_tool::is_direct(world)
        && crate::paint_receivers::any_eligible(world)
    {
        crate::direct_uv_tool::start_on_objects(world);
    }
    #[cfg(not(feature = "mesh_painting"))]
    let _ = (entered, has_canvas);
}

#[cfg(all(test, feature = "sculpting", feature = "mesh_painting"))]
mod tests {
    use super::*;
    use crate::{PaintMode, SculptEvent, Selectable, Selected};
    use bevy::ecs::message::Messages;
    use bevy::ecs::system::RunSystemOnce;

    fn world() -> World {
        let mut world = World::new();
        world.init_resource::<EditModeState>();
        world.init_resource::<ModeRequest>();
        world.init_resource::<PaintMode>();
        world.init_resource::<crate::SculptState>();
        world.init_resource::<crate::ActiveCanvasPlane>();
        world.init_resource::<crate::OutboundUiMessages>();
        world.init_resource::<Messages<SculptEvent>>();
        world.init_resource::<Messages<crate::MeshEditEvent>>();
        world
    }
    fn object(world: &mut World, id: &str) -> Entity {
        world
            .spawn((Mesh3d(Handle::default()), Selectable { id: id.into() }))
            .id()
    }
    fn entered(world: &mut World) -> Vec<Entity> {
        world
            .resource_mut::<Messages<SculptEvent>>()
            .drain()
            .filter_map(|e| match e {
                SculptEvent::Enter { entity } => Some(entity),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn sculpt_button_uses_the_selection_and_explains_when_it_is_missing() {
        let mut world = world();
        let first = object(&mut world, "a");
        request(&mut world, EditMode::Sculpt);
        world.run_system_once(apply_mode_request).unwrap();
        assert_eq!(
            entered(&mut world),
            [first],
            "a single object needs no selection"
        );
        let second = object(&mut world, "b");
        request(&mut world, EditMode::Sculpt);
        world.run_system_once(apply_mode_request).unwrap();
        assert!(entered(&mut world).is_empty());
        world.entity_mut(second).insert(Selected);
        request(&mut world, EditMode::Sculpt);
        world.run_system_once(apply_mode_request).unwrap();
        assert_eq!(entered(&mut world), [second]);
    }

    #[test]
    fn without_a_selection_sculpting_takes_the_object_in_the_middle_of_the_view() {
        let mut world = world();
        world.spawn((
            crate::MainCamera,
            GlobalTransform::from(
                Transform::from_xyz(0., 0., 5.).looking_at(Vec3::new(1., 0., 0.), Vec3::Y),
            ),
        ));
        let mut wanted = None;
        for (id, x, z) in [("left", -1., 0.), ("middle", 1., 0.), ("behind", -1., 10.)] {
            let entity = object(&mut world, id);
            let place = GlobalTransform::from(Transform::from_xyz(x, 0., z));
            world.entity_mut(entity).insert(place);
            if id == "middle" {
                wanted = Some(entity);
            }
        }
        request(&mut world, EditMode::Sculpt);
        world.run_system_once(apply_mode_request).unwrap();
        assert_eq!(entered(&mut world), [wanted.unwrap()]);
    }

    #[test]
    fn switching_modes_closes_the_open_one_first() {
        let mut world = world();
        let entity = object(&mut world, "a");
        world.resource_mut::<PaintMode>().active = true;
        request(&mut world, EditMode::Sculpt);
        world.run_system_once(apply_mode_request).unwrap();
        assert!(!world.resource::<PaintMode>().active);
        assert!(entered(&mut world).is_empty());
        world.run_system_once(apply_mode_request).unwrap();
        assert_eq!(entered(&mut world), [entity]);
        // Sculpting stays open until its own exit has been processed.
        world.resource_mut::<crate::SculptState>().active = true;
        request(&mut world, EditMode::Paint);
        world.run_system_once(apply_mode_request).unwrap();
        assert!(!world.resource::<PaintMode>().active);
        assert!(matches!(
            world.resource_mut::<Messages<SculptEvent>>().drain().next(),
            Some(SculptEvent::Exit)
        ));
        world.resource_mut::<crate::SculptState>().active = false;
        world.run_system_once(apply_mode_request).unwrap();
        assert!(world.resource::<PaintMode>().active);
    }

    #[test]
    fn a_refused_exit_reports_the_unsatisfied_request_once() {
        let mut world = world();
        world.resource_mut::<crate::SculptState>().active = true;
        request(&mut world, EditMode::Paint);
        for _ in 0..MODE_CHANGE_FRAMES + 3 {
            world.run_system_once(apply_mode_request).unwrap();
        }
        assert!(!is_requested(&world));
        assert_eq!(current(&world), EditMode::Sculpt);
        assert!(matches!(
            world.resource::<crate::OutboundUiMessages>().messages.as_slice(),
            [pentimento_ipc::BevyToUi::Error { code, .. }] if code == "mode_change_rejected"
        ));
    }
}
