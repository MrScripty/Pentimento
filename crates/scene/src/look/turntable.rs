//! Turns the view or the lights slowly, to see an object from all sides.
//!
//! Turning the lights changes only where they shine from on the screen. The document
//! keeps the places that the user gave them.

use super::surroundings::Turned;
use super::{SceneLight, SceneLook, object_mode};
use crate::{MainCamera, OrbitCamera, SunLight};
use bevy::prelude::*;
use std::f32::consts::TAU;

pub(super) struct TurntablePlugin;

impl Plugin for TurntablePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Turned>()
            .add_systems(
                Update,
                turn.run_if(object_mode.and_then(resource_exists::<Time>)),
            )
            .add_systems(
                PostUpdate,
                turn_lights
                    .after(TransformSystems::Propagate)
                    .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate)
                    .before(bevy::light::SimulationLightSystems::UpdateDirectionalLightCascades),
            );
    }
}

/// Turn by the time that has passed.
fn turn(
    time: Res<Time>,
    look: Res<SceneLook>,
    mut turned: ResMut<Turned>,
    mut cameras: Query<&mut OrbitCamera, With<MainCamera>>,
) {
    let Some(turntable) = look.turntable else {
        turned.set_if_neq(Turned(0.0));
        return;
    };
    let angle = time.delta_secs() * TAU / turntable.seconds;
    if turntable.lights {
        turned.0 = (turned.0 + angle) % TAU;
        return;
    }
    turned.set_if_neq(Turned(0.0));
    for mut orbit in &mut cameras {
        orbit.yaw = (orbit.yaw + angle) % TAU;
    }
}

type Light = Or<(With<SceneLight>, With<SunLight>)>;

/// Show the lights where the turntable has brought them.
fn turn_lights(
    turned: Res<Turned>,
    mut lights: Query<(&Transform, &mut GlobalTransform), Light>,
    cameras: Query<&OrbitCamera, With<MainCamera>>,
) {
    if turned.0 == 0.0 && !turned.is_changed() {
        return;
    }
    let around = cameras.iter().next().map_or(Vec3::ZERO, |o| o.target);
    let rotation = Quat::from_rotation_y(turned.0);
    for (place, mut shown) in &mut lights {
        let mut place = *place;
        place.rotate_around(around, rotation);
        shown.set_if_neq(GlobalTransform::from(place));
    }
}
