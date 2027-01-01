//! Commands from the interface, and the state it is told in return.

use super::history::{self, Change, SceneHistory, Subject};
use super::light_pattern::{self, Slide};
use super::medium;
use super::{Ground, LookSettings, SceneLight, SceneLook, cameras, lights, tell};
#[cfg(feature = "mesh_painting")]
use crate::live_pictures::LivePictures;
use crate::object_material::{self, OwnMaterial};
use crate::{CanvasPlane, OutboundUiMessages, Selected};
use bevy::prelude::*;
#[cfg(feature = "mesh_painting")]
use pentimento_ipc::SurfaceState;
use pentimento_ipc::{
    AmbientOcclusionSettings, BevyToUi, LightKind, LightPattern, LightPatternKind, LightSettings,
    LightingSettings, LookCommand, LookState, Medium, ObjectMaterial, SceneLightInfo,
    SceneObjectCommand, SelectedMaterial, Surroundings, SurroundingsKind, Turntable, ViewSettings,
};
use std::sync::Arc;

/// Longest name of a light in bytes.
pub(super) const LONGEST_NAME: usize = 256;

pub(super) struct StatePlugin;

impl Plugin for StatePlugin {
    fn build(&self, app: &mut App) {
        #[cfg(feature = "mesh_painting")]
        app.init_resource::<SurfaceEditor>()
            .add_systems(Last, draw_surface);
        app.init_resource::<Published>()
            .add_systems(Last, publish)
            .add_systems(
                Update,
                lights::pick_focus
                    .after(crate::picking::clicks::resolve)
                    .run_if(|look: Res<SceneLook>| look.picking_focus)
                    .before(crate::selection::handle_click_selection),
            );
    }
}

/// The state as the interface knows it, once it has asked.
#[derive(Resource, Default)]
struct Published {
    wanted: bool,
    last: Option<LookState>,
}

/// What an interface does with the nodes of an object's material.
#[cfg(feature = "mesh_painting")]
#[derive(Resource, Default)]
struct SurfaceEditor {
    /// Number of the last change, which it waits for.
    edit: u32,
    shown: bool,
}

/// Draw pictures of the nodes that an interface shows.
#[cfg(feature = "mesh_painting")]
fn draw_surface(
    editor: Res<SurfaceEditor>,
    pictures: Option<ResMut<LivePictures>>,
    outbound: Option<ResMut<OutboundUiMessages>>,
    objects: Query<(Entity, Option<&crate::surface_shading::OwnSurface>), OneMaterial>,
) {
    if editor.shown
        && let (Some(mut pictures), Some(mut outbound)) = (pictures, outbound)
    {
        let (owner, surface) = objects.single().ok().unzip();
        pictures.update_surface(owner, surface.flatten().map(|s| &*s.graph), &mut outbound);
    }
}

pub(crate) fn dispatch(world: &mut World, command: &LookCommand) {
    if matches!(command, LookCommand::GetState) {
        crate::animation::timeline::request(world);
        *world.resource_mut::<Published>() = Published {
            wanted: true,
            last: None,
        };
        return;
    }
    let done = match command.clone() {
        #[cfg(target_arch = "wasm32")]
        LookCommand::LoadSurroundings { .. }
        | LookCommand::SavePicture(_)
        | LookCommand::LoadLightPicture { .. } => Err("Choose a file in the browser.".into()),
        LookCommand::GetState => Ok(()),
        LookCommand::AddLight { kind } => add_light(world, LightSettings::new(kind)),
        LookCommand::SetLight { id, light } => set_light(world, id, light),
        LookCommand::RenameLight { id, name } => rename_light(world, id, name),
        LookCommand::SwitchLights { ids, enabled } => {
            change_lights(world, &ids, |light| light.enabled = enabled)
        }
        LookCommand::GroupLights { ids, group } => {
            change_lights(world, &ids, |light| light.group.clone_from(&group))
        }
        LookCommand::SaveCamera => cameras::save(world),
        LookCommand::UseCamera { id } => cameras::look_through(world, id),
        LookCommand::UpdateCamera { id } => cameras::update(world, id),
        LookCommand::RenameCamera { id, name } => cameras::rename(world, id, &name),
        LookCommand::RemoveCamera { id } => cameras::remove(world, id),
        LookCommand::SelectLight { id } => find_light(world, id).map(|(entity, _)| {
            crate::selection::clear(world);
            crate::selection::add(world, entity);
        }),
        LookCommand::SetSurroundings(next) => set_surroundings(world, next),
        #[cfg(not(target_arch = "wasm32"))]
        LookCommand::LoadSurroundings { path } => {
            super::surroundings::load(world, &path);
            Ok(())
        }
        LookCommand::ShowGround { visible } => {
            show_ground(world, visible);
            Ok(())
        }
        LookCommand::SetView(next) => set_view(world, next),
        LookCommand::SetRender(next) => set_render(world, next),
        LookCommand::SetBounce(next) => set_bounce(world, next),
        LookCommand::AdjustBounce(change) => {
            let next = change.apply(world.resource::<SceneLook>().bounce);
            set_bounce(world, next)
        }
        LookCommand::PickFocus { active } => {
            world.resource_mut::<SceneLook>().picking_focus = active;
            Ok(())
        }
        LookCommand::SetMaterial(next) => set_material(world, next),
        #[cfg(feature = "mesh_painting")]
        LookCommand::SetSurface { owner, graph, edit } => {
            if let Some(expected) = owner
                && material_owner(world).is_none_or(|e| e.to_bits().to_string() != expected)
            {
                Err(
                    "Selection changed. Select the original object before editing its nodes."
                        .to_owned(),
                )
            } else {
                world.resource_mut::<SurfaceEditor>().edit = edit;
                set_surface(world, graph.as_ref())
            }
        }
        #[cfg(feature = "mesh_painting")]
        LookCommand::ShowSurface { shown } => {
            world.resource_mut::<SurfaceEditor>().shown = shown;
            if let Some(mut pictures) = world.get_resource_mut::<LivePictures>() {
                pictures.show_surface(shown);
            }
            Ok(())
        }
        #[cfg(not(feature = "mesh_painting"))]
        LookCommand::SetSurface { .. } | LookCommand::ShowSurface { .. } => Ok(()),
        LookCommand::SetTurntable(next) => set_turntable(world, next),
        #[cfg(not(target_arch = "wasm32"))]
        LookCommand::SavePicture(request) => {
            super::picture::begin(world, request);
            Ok(())
        }
        LookCommand::Object(command) => object_command(world, command),
        #[cfg(not(target_arch = "wasm32"))]
        LookCommand::LoadLightPicture { id, path } => load_picture(world, id, &path),
        LookCommand::SetMedium(next) => set_medium(world, next),
        LookCommand::StartMedium(kind) => set_medium(world, Some(Medium::new(kind))),
    };
    if let Err(message) = done {
        // The interface goes back to what is true.
        world.resource_mut::<Published>().last = None;
        tell(world, message);
    }
}

fn add_light(world: &mut World, settings: LightSettings) -> Result<(), String> {
    use crate::MainCamera;
    lights::check_ids(world, 1)?;
    let camera = world
        .query_filtered::<(&crate::OrbitCamera, &Transform), With<MainCamera>>()
        .iter(world)
        .next()
        .map(|(orbit, place)| lights::beside_camera(orbit, place));
    let place = camera
        .unwrap_or_else(|| Transform::from_xyz(2.0, 3.0, 2.0).looking_at(Vec3::ZERO, Vec3::Y));
    let name = lights::name(settings.kind).to_owned();
    let light = lights::spawn(world, settings, None, name, place);
    let previous = crate::selection::take(world);
    crate::selection::add(world, light);
    history::added(world, vec![light], Some(previous));
    Ok(())
}

fn find_light(world: &mut World, id: u32) -> Result<(Entity, SceneLight), String> {
    let mut lights = world.query::<(Entity, &SceneLight)>();
    let found = lights.iter(world).find(|(_, light)| light.id == id);
    found
        .map(|(entity, light)| (entity, light.clone()))
        .ok_or("This light is no longer there.".into())
}

fn set_light(world: &mut World, id: u32, next: LightSettings) -> Result<(), String> {
    lights::validate(&next)?;
    let (entity, before) = find_light(world, id)?;
    if next.kind != before.settings.kind {
        return Err("A light cannot become one of another kind. Add a new one.".into());
    }
    if next == before.settings {
        return Ok(());
    }
    let next = SceneLight {
        settings: next,
        ..before.clone()
    };
    change_light(world, entity, Subject::Light(id), before, next)
}

/// Change several lights in one step.
fn change_lights(
    world: &mut World,
    ids: &[u32],
    change: impl Fn(&mut LightSettings),
) -> Result<(), String> {
    let mut lights = Vec::new();
    for &id in ids {
        let (entity, light) = find_light(world, id)?;
        let mut next = light.clone();
        change(&mut next.settings);
        lights::validate(&next.settings)?;
        if next != light {
            lights.push((entity, light, next));
        }
    }
    if lights.is_empty() {
        return Ok(());
    }
    let mut before = Vec::with_capacity(lights.len());
    for (entity, light, next) in lights {
        let name = world.get::<Name>(entity).cloned().unwrap_or_default();
        world.entity_mut(entity).insert(next);
        before.push((entity, light, name));
    }
    history::record(world, Subject::Once, Change::Lights(before));
    Ok(())
}

/// Record a complete, independently editable light.
fn change_light(
    world: &mut World,
    entity: Entity,
    subject: Subject,
    before: SceneLight,
    next: SceneLight,
) -> Result<(), String> {
    light_pattern::check_slide(&next.settings, next.slide.is_some())?;
    let name = world.get::<Name>(entity).cloned().unwrap_or_default();
    history::record(world, subject, Change::Lights(vec![(entity, before, name)]));
    world.entity_mut(entity).insert(next);
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn load_picture(world: &mut World, id: u32, path: &str) -> Result<(), String> {
    let (_, light) = find_light(world, id)?;
    if !matches!(
        light.settings.kind,
        LightKind::Spot | LightKind::Directional
    ) {
        return Err("Only spot and directional lights shine through a picture.".into());
    }
    light_pattern::load(world, id, path);
    Ok(())
}

/// Let a light shine through a picture that has been read.
pub(super) fn use_slide(world: &mut World, id: u32, slide: Slide) -> Result<(), String> {
    let (entity, before) = find_light(world, id)?;
    if !matches!(
        before.settings.kind,
        LightKind::Spot | LightKind::Directional
    ) {
        return Err("Only spot and directional lights shine through a picture.".into());
    }
    let mut next = before.clone();
    // The same picture in another light is the same texture.
    let mut lights = world.query::<&SceneLight>();
    let mut known = lights.iter(world).filter_map(|light| light.slide.as_ref());
    let known = known.find(|known| ***known == slide).cloned();
    next.slide = Some(known.unwrap_or_else(|| Arc::new(slide)));
    match &mut next.settings.pattern {
        Some(pattern) => pattern.kind = LightPatternKind::Picture,
        none => {
            let kind = next.settings.kind;
            *none = Some(LightPattern::new(LightPatternKind::Picture, kind));
        }
    }
    change_light(world, entity, Subject::Once, before, next)
}

fn rename_light(world: &mut World, id: u32, name: String) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.len() > LONGEST_NAME {
        return Err("Enter a shorter name that is not empty.".into());
    }
    let (entity, light) = find_light(world, id)?;
    let before = world.get::<Name>(entity).cloned().unwrap_or_default();
    if before.as_str() != name {
        history::record(
            world,
            Subject::Once,
            Change::Lights(vec![(entity, light, before)]),
        );
        world.entity_mut(entity).insert(Name::new(name.to_owned()));
    }
    Ok(())
}

pub(super) fn validate_surroundings(next: &Surroundings) -> Result<(), String> {
    let unit = |v: &f32| (0.0..=1.0).contains(v);
    let valid = (-360.0..=360.0).contains(&next.rotation)
        && (0.0..=100.0).contains(&next.brightness)
        && unit(&next.blur)
        && next.background_color.iter().all(unit);
    valid
        .then_some(())
        .ok_or("These surroundings are not possible.".into())
}

/// Remember the present settings before a change of one part of them.
pub(super) fn record_settings(world: &mut World, subject: Subject) {
    let before = Box::new(LookSettings::of(world));
    history::record(world, subject, Change::Settings(before));
}

fn set_surroundings(world: &mut World, next: Surroundings) -> Result<(), String> {
    validate_surroundings(&next)?;
    let look = world.resource::<SceneLook>();
    if next.kind == SurroundingsKind::Image && look.panorama.is_none() {
        return Err("Choose a .hdr or .exr file first.".into());
    }
    if next != look.surroundings {
        let subject = match next.kind == look.surroundings.kind {
            true => Subject::Surroundings,
            false => Subject::Once,
        };
        record_settings(world, subject);
        world.resource_mut::<SceneLook>().surroundings = next;
    }
    Ok(())
}

/// Use a panorama that has been read.
pub(super) fn use_panorama(world: &mut World, panorama: super::Panorama) {
    record_settings(world, Subject::Once);
    let mut look = world.resource_mut::<SceneLook>();
    look.panorama = Some(std::sync::Arc::new(panorama));
    look.surroundings.kind = SurroundingsKind::Image;
}

fn show_ground(world: &mut World, visible: bool) {
    let mut grounds = world.query_filtered::<(Entity, &Visibility), With<Ground>>();
    let before: Vec<_> = grounds.iter(world).map(|(e, v)| (e, *v)).collect();
    if before.is_empty() {
        if visible {
            add_ground(world);
        }
        return;
    }
    let next = match visible {
        true => Visibility::Visible,
        false => Visibility::Hidden,
    };
    for (entity, _) in &before {
        world.entity_mut(*entity).insert(next);
    }
    history::record(world, Subject::Once, Change::Shown(before));
}

/// Lay the ground that a new project does not have.
fn add_ground(world: &mut World) {
    let ground = world.resource_scope(|world, mut meshes: Mut<Assets<Mesh>>| {
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        crate::ground(&mut meshes, &mut materials)
    });
    let ground = world.spawn(ground).id();
    history::added(world, vec![ground], None);
}

pub(super) fn validate_view(view: &ViewSettings) -> Result<(), String> {
    let valid = (-6.0..=24.0).contains(&view.exposure)
        && (5.0..=120.0).contains(&view.field_of_view)
        && (0.0..=1.0).contains(&view.bloom)
        && view.focus.is_none_or(|f| (0.01..=10_000.0).contains(&f))
        && (0.1..=64.0).contains(&view.aperture)
        && (0.0..=ViewSettings::LONGEST_SHUTTER).contains(&view.shutter);
    valid
        .then_some(())
        .ok_or("These camera values are not possible.".into())
}

fn set_bounce(world: &mut World, next: pentimento_ipc::BounceSettings) -> Result<(), String> {
    next.validate()?;
    if world.resource::<SceneLook>().bounce != next {
        record_settings(world, Subject::Bounce);
        world.resource_mut::<SceneLook>().bounce = next;
    }
    Ok(())
}

pub(crate) fn set_render(
    world: &mut World,
    next: pentimento_ipc::RenderProfile,
) -> Result<(), String> {
    next.validate()?;
    if next != world.resource::<SceneLook>().render {
        record_settings(world, Subject::Render);
        world.resource_mut::<SceneLook>().render = next;
    }
    Ok(())
}

pub(super) fn set_view(world: &mut World, next: ViewSettings) -> Result<(), String> {
    validate_view(&next)?;
    if next != world.resource::<SceneLook>().view {
        record_settings(world, Subject::View);
        world.resource_mut::<SceneLook>().view = next;
    }
    Ok(())
}

fn set_medium(world: &mut World, next: Option<Medium>) -> Result<(), String> {
    next.as_ref().map_or(Ok(()), medium::validate)?;
    let kind = |medium: &Option<Medium>| medium.as_ref().map(|m| m.kind);
    let now = &world.resource::<SceneLook>().medium;
    if next != *now {
        let subject = match kind(&next) == kind(now) {
            true => Subject::Medium,
            false => Subject::Once,
        };
        record_settings(world, subject);
        world.resource_mut::<SceneLook>().medium = next;
    }
    Ok(())
}

pub(super) fn focus_at(world: &mut World, depth: f32) {
    let mut view = world.resource::<SceneLook>().view.clone();
    view.focus = Some(depth.clamp(0.01, 10_000.0));
    view.depth_of_field = true;
    if let Err(message) = set_view(world, view) {
        tell(world, message);
    }
}

/// Change the sun and the air.
pub(crate) fn set_sky(world: &mut World, next: LightingSettings) {
    let Some(sky) = world.get_resource::<crate::SceneLighting>() else {
        return;
    };
    if let Err(message) = crate::project::validate_lighting(&next) {
        world.resource_mut::<Published>().last = None;
        return tell(world, message);
    }
    if sky.settings != next {
        record_settings(world, Subject::Sky);
        world.resource_mut::<crate::SceneLighting>().settings = next;
    }
}

/// Change the shading of corners.
pub(crate) fn set_shading(world: &mut World, next: AmbientOcclusionSettings) {
    let Some(shading) = world.get_resource::<crate::SceneAmbientOcclusion>() else {
        return;
    };
    if let Err(message) = crate::project::validate_ambient_occlusion(&next) {
        world.resource_mut::<Published>().last = None;
        return tell(world, message);
    }
    if shading.settings != next {
        record_settings(world, Subject::Shading);
        let mut shading = world.resource_mut::<crate::SceneAmbientOcclusion>();
        shading.update(next);
    }
}

type OneMaterial = (
    With<Selected>,
    With<MeshMaterial3d<StandardMaterial>>,
    Without<CanvasPlane>,
);

/// The object whose material is shown: the only one that is selected.
fn material_owner(world: &mut World) -> Option<Entity> {
    let mut selected = world.query_filtered::<Entity, OneMaterial>();
    let mut selected = selected.iter(world);
    selected.next().filter(|_| selected.next().is_none())
}

fn set_material(world: &mut World, next: ObjectMaterial) -> Result<(), String> {
    change_material(world, |before| Ok(before.with(next)))
}

/// Make the material of the selected object of nodes, or leave it as it is without them.
#[cfg(feature = "mesh_painting")]
fn set_surface(world: &mut World, graph: Option<&serde_json::Value>) -> Result<(), String> {
    change_material(world, |before| before.with_surface(graph))
}

fn change_material(
    world: &mut World,
    change: impl FnOnce(&OwnMaterial) -> Result<OwnMaterial, String>,
) -> Result<(), String> {
    let owner = material_owner(world).ok_or("Select one object to change its material.")?;
    let before = object_material::read(world, owner).ok_or("This object has no material.")?;
    let next = change(&before)?;
    if before != next {
        object_material::write(world, owner, &next)?;
        let change = Change::Material(owner, Box::new(before));
        history::record(world, Subject::Material(owner), change);
    }
    Ok(())
}

fn set_turntable(world: &mut World, next: Option<Turntable>) -> Result<(), String> {
    if next.is_some_and(|t| !(2.0..=600.0).contains(&t.seconds)) {
        return Err("One turn takes between 2 seconds and 10 minutes.".into());
    }
    world.resource_mut::<SceneLook>().turntable = next;
    Ok(())
}

pub(super) fn object_command(world: &mut World, command: SceneObjectCommand) -> Result<(), String> {
    let brush = world
        .get_resource::<crate::GizmoState>()
        .is_some_and(|gizmo| !gizmo.always_visible || gizmo.is_active);
    if brush {
        return Err("Finish what you are doing and switch to Object mode first.".into());
    }
    let selected = |world: &mut World| -> Vec<Entity> {
        let mut selected = world.query_filtered::<Entity, With<Selected>>();
        let mut selected: Vec<_> = selected.iter(world).collect();
        selected.sort();
        selected
    };
    match command {
        SceneObjectCommand::Undo => {
            history::undo(world);
        }
        SceneObjectCommand::Redo => {
            history::redo(world);
        }
        SceneObjectCommand::Delete => {
            let selected = selected(world);
            remove_objects(world, selected)?;
        }
        SceneObjectCommand::EditableCopy => {
            let selected = selected(world);
            super::copies::duplicate_as(world, &selected, true)?;
        }
        SceneObjectCommand::Duplicate => {
            let selected = selected(world);
            super::duplicate_objects(world, &selected)?;
        }
    }
    Ok(())
}

/// Delete objects and lights so that they can come back with undo.
pub fn remove_objects(world: &mut World, entities: Vec<Entity>) -> Result<(), String> {
    #[cfg(feature = "mesh_painting")]
    for entity in &entities {
        let plane = world.get::<CanvasPlane>(*entity).map(|c| c.plane_id);
        let targets = world.get_resource::<crate::ProjectionTargets>();
        if let (Some(plane), Some(targets)) = (plane, targets)
            && targets.shows_plane(plane)
        {
            return Err(
                "Paint from this canvas is still on an object, so it stays. Apply or \
                        clear that paint first."
                    .into(),
            );
        }
    }
    if let Some(mut canvas) = world.get_resource_mut::<crate::ActiveCanvasPlane>()
        && canvas.entity.is_some_and(|e| entities.contains(&e))
    {
        canvas.entity = None;
    }
    if let Some(mut paint) = world.get_resource_mut::<crate::PaintMode>()
        && paint.direct_target.is_some_and(|e| entities.contains(&e))
    {
        paint.direct_target = None;
    }
    history::remove(world, entities);
    Ok(())
}

fn state(world: &mut World) -> LookState {
    let mut lights = world.query::<(&SceneLight, &Name, Has<Selected>)>();
    let mut lights: Vec<SceneLightInfo> = lights
        .iter(world)
        .map(|(light, name, selected)| SceneLightInfo {
            id: light.id,
            name: name.to_string(),
            selected,
            light: light.settings.clone(),
            picture: light.slide.as_ref().map(|slide| slide.name.clone()),
        })
        .collect();
    lights.sort_by_key(|light| light.id);
    let mut selected = world.query_filtered::<(), With<Selected>>();
    let selected = selected.iter(world).count() as u32;
    let mut grounds = world.query_filtered::<&Visibility, With<Ground>>();
    let ground = grounds.iter(world).any(|v| *v != Visibility::Hidden);
    let material = material_owner(world).and_then(|owner| {
        let name = world.get::<Name>(owner).map_or("Object", |n| n.as_str());
        let own = object_material::read(world, owner)?;
        Some(SelectedMaterial {
            owner: Some(owner.to_bits().to_string()),
            name: name.to_owned(),
            material: own.values,
            #[cfg(feature = "mesh_painting")]
            surface: own.surface.map(|surface| SurfaceState {
                graph: serde_json::to_value(&*surface.graph).unwrap_or_default(),
                edit: world.resource::<SurfaceEditor>().edit,
            }),
            #[cfg(not(feature = "mesh_painting"))]
            surface: None,
        })
    });
    let light_patterns = light_pattern::packed::available(world);
    let busy = super::picture::busy(world);
    #[cfg(not(target_arch = "wasm32"))]
    let light_patterns = light_patterns
        || world
            .get_resource::<light_pattern::Patterns>()
            .is_some_and(|patterns| patterns.usable);
    let settings = LookSettings::of(world);
    let look = world.resource::<SceneLook>();
    let history = world.resource::<SceneHistory>();
    LookState {
        lights,
        surroundings: settings.surroundings,
        panorama: settings.panorama.map(|p| p.name.clone()),
        ground,
        view: settings.view,
        render: settings.render,
        bounce: settings.bounce,
        bounce_status: super::bounce::status(world, settings.bounce),
        sky: settings.sky,
        ambient_occlusion: settings.shading,
        material,
        selected,
        can_undo: history.can_undo(),
        can_redo: history.can_redo(),
        picking_focus: look.picking_focus,
        turntable: look.turntable,
        busy,
        light_patterns,
        medium: settings.medium,
        cameras: settings.cameras,
    }
}

/// Tell the interface when something it shows has changed.
fn publish(world: &mut World) {
    if !world.resource::<Published>().wanted {
        return;
    }
    let now = state(world);
    if world.resource::<Published>().last.as_ref() == Some(&now) {
        return;
    }
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::LookStateChanged(Box::new(now.clone())));
        world.resource_mut::<Published>().last = Some(now);
    }
}
