//! Turning and placing the selected light by pointing at surfaces.
use super::RenderPage;
use super::drag::{Drag, Step};
use crate::look::SceneLight;
use crate::look::history::{self, Change, Subject};
use crate::picking::ObjectPicker;
use crate::{MainCamera, Selected};
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use pentimento_ipc::{LightKind, RenderTool};

/// The light that the present drag moves.
pub(super) struct Held {
    light: Entity,
    kind: LightKind,
    before: Transform,
    /// Metres from the lamp to the highlight. A drag keeps it.
    distance: Option<f32>,
}

/// Turn a light towards a point without tilting it more than needed.
fn aimed(place: &Transform, at: Vec3) -> Transform {
    let toward = at - place.translation;
    if toward.length_squared() < 1e-10 {
        return *place;
    }
    let up = match toward.normalize().dot(Vec3::Y).abs() > 0.999 {
        true => Vec3::Z,
        false => Vec3::Y,
    };
    place.looking_at(at, up)
}

/// Where a light belongs so that the eye sees its reflection at a point of a surface.
fn reflected(place: &Transform, eye: Vec3, at: Vec3, normal: Vec3, distance: f32) -> Transform {
    let view = (eye - at).normalize_or(normal);
    let normal = if normal.dot(view) < 0. {
        -normal
    } else {
        normal
    };
    let toward = (2. * normal.dot(view) * normal - view).normalize_or(normal);
    aimed(&place.with_translation(at + toward * distance), at)
}

type Chosen<'a> = (Entity, &'a SceneLight, &'a Transform);

#[allow(clippy::too_many_arguments)]
pub(super) fn place(
    page: Res<RenderPage>,
    drag: Res<Drag>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&RenderLayers>), With<MainCamera>>,
    lights: Query<Chosen, With<Selected>>,
    known: Query<(), With<SceneLight>>,
    mut picker: ObjectPicker,
    mut held: Local<Option<Held>>,
    mut commands: Commands,
) {
    if !matches!(page.tool, RenderTool::Aim | RenderTool::Highlight) {
        return;
    }
    let mut pointer = None;
    for step in &drag.steps {
        match *step {
            Step::Began(at) => {
                *held = match lights.single() {
                    Ok((_, light, _))
                        if light.settings.kind == LightKind::Point
                            && page.tool == RenderTool::Aim =>
                    {
                        tell(
                            &mut commands,
                            "A point light shines in all directions. Aim a spot, area or \
                             directional light.",
                        );
                        None
                    }
                    Ok((entity, light, place)) => Some(Held {
                        light: entity,
                        kind: light.settings.kind,
                        before: *place,
                        distance: None,
                    }),
                    Err(_) => {
                        tell(&mut commands, "Select one light in the list first.");
                        None
                    }
                };
                pointer = Some(at);
            }
            Step::Moved { to, .. } => pointer = Some(to),
            Step::Ended { .. } => {
                if let Some(held) = held.take() {
                    commands.queue(move |world: &mut World| finish(world, &held));
                }
            }
            Step::GivenUp => {
                if let Some(held) = held.take() {
                    commands.queue(move |world: &mut World| set(world, held.light, held.before));
                }
            }
        }
    }
    // A click arrives with its end, so the light may be let go already.
    let (Some(pointer), Ok((camera, view, layers))) = (pointer, cameras.single()) else {
        return;
    };
    let Ok(ray) = camera.viewport_to_world(view, pointer) else {
        return;
    };
    let Some(held) = &mut *held else { return };
    let mut hits = picker.hits(ray, layers);
    hits.retain(|(entity, ..)| !known.contains(*entity));
    let Some((_, _, at, normal)) = hits.into_iter().min_by(|a, b| a.1.total_cmp(&b.1)) else {
        return;
    };
    let next = if page.tool == RenderTool::Aim {
        aimed(&held.before, at)
    } else {
        let reach = held.before.translation.distance(at).max(0.05);
        let distance = *held.distance.get_or_insert(reach);
        let next = reflected(&held.before, view.translation(), at, normal, distance);
        match held.kind {
            // Its place means nothing, and its sign stays where the user left it.
            LightKind::Directional => held.before.with_rotation(next.rotation),
            _ => next,
        }
    };
    let light = held.light;
    commands.queue(move |world: &mut World| set(world, light, next));
}

fn set(world: &mut World, light: Entity, place: Transform) {
    if let Some(mut now) = world.get_mut::<Transform>(light) {
        now.set_if_neq(place);
    }
}

/// The whole drag is one step of undo.
fn finish(world: &mut World, held: &Held) {
    if world
        .get::<Transform>(held.light)
        .is_some_and(|now| *now != held.before)
    {
        let before = vec![(held.light, held.before)];
        history::record(world, Subject::Once, Change::Moved(before));
    }
}

fn tell(commands: &mut Commands, message: &'static str) {
    commands.queue(move |world: &mut World| super::tell(world, message.into()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_aimed_light_shines_at_the_point_also_straight_down() {
        let place = Transform::from_xyz(1., 4., 2.);
        for at in [Vec3::ZERO, Vec3::new(1., 0., 2.), Vec3::new(5., 4., 2.)] {
            let aimed = aimed(&place, at);
            assert_eq!(aimed.translation, place.translation);
            let toward = (at - place.translation).normalize();
            assert!(aimed.forward().dot(toward) > 0.9999, "{at}");
            assert!(aimed.rotation.is_finite());
        }
        assert_eq!(aimed(&place, place.translation), place);
    }

    #[test]
    fn a_highlight_appears_where_the_pointer_is() {
        let (eye, at) = (Vec3::new(0., 3., 5.), Vec3::new(0.5, 0., 0.2));
        let normal = Vec3::new(0.1, 1., 0.3).normalize();
        // A surface that is seen from behind reflects at the side that is seen.
        for normal in [normal, -normal] {
            let light = reflected(&Transform::IDENTITY, eye, at, normal, 2.5);
            assert!((light.translation.distance(at) - 2.5).abs() < 1e-4);
            let toward_light = (light.translation - at).normalize();
            let half = (toward_light + (eye - at).normalize()).normalize();
            assert!(
                half.dot(normal).abs() > 0.9999,
                "half way between lies the normal"
            );
            assert!(light.forward().dot(-toward_light) > 0.9999);
        }
    }
}
