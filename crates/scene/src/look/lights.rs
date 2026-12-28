//! Lights that the user places, moves and changes like objects.

use super::light_pattern::{self, Slide};
use super::{SceneLook, object_mode};
use crate::{GizmoState, MainCamera, Selected};
use bevy::light::RectLight;
use bevy::prelude::*;
use pentimento_ipc::{LightKind, LightSettings};
use std::f32::consts::PI;
use std::sync::Arc;

/// Dimmest light in lux that still matters, which bounds how far a light reaches.
const DIMMEST: f32 = 0.5;
/// Size of a light's sign relative to its distance.
const SIGN: f32 = 0.022;

/// A light of the document. The renderer's own component follows from it.
#[derive(Component, Clone, Debug, PartialEq)]
pub(crate) struct SceneLight {
    pub id: u32,
    pub settings: LightSettings,
    /// The picture that was chosen for its pattern. It stays with the light while
    /// another pattern is shown.
    pub slide: Option<Arc<Slide>>,
}

impl SceneLight {
    /// What the selection calls this light.
    pub fn selection_id(id: u32) -> String {
        format!("light_{id}")
    }
}

pub(super) struct LightsPlugin;

impl Plugin for LightsPlugin {
    fn build(&self, app: &mut App) {
        #[cfg(target_arch = "wasm32")]
        app.add_systems(PostUpdate, primary_sun.before(TransformSystems::Propagate));
        app.add_systems(
            PostUpdate,
            (keep_scale, show_lights.before(TransformSystems::Propagate)),
        )
        .add_systems(
            Update,
            draw_signs.run_if(object_mode.and_then(resource_exists::<GizmoConfigStore>)),
        );
    }
}

pub(super) fn validate(light: &LightSettings) -> Result<(), String> {
    let unit = |v: &f32| (0.0..=1.0).contains(v);
    let valid = light.color.iter().all(unit)
        && unit(&light.blend)
        && light
            .temperature
            .is_none_or(|k| (1000.0..=20_000.0).contains(&k))
        && (0.0..=1.0e9).contains(&light.intensity)
        && (0.0..=10.0).contains(&light.radius)
        && (1.0..=160.0).contains(&light.cone)
        && light.size.iter().all(|v| (0.01..=100.0).contains(v));
    valid
        .then_some(())
        .ok_or("These light values are not possible.".to_owned())?;
    light_pattern::validate(light)
}

pub(super) fn name(kind: LightKind) -> &'static str {
    match kind {
        LightKind::Point => "Point light",
        LightKind::Spot => "Spot light",
        LightKind::Directional => "Directional light",
        LightKind::Area => "Area light",
    }
}

/// Linear colour of a glowing body, no part of which is brighter than one. This is
/// the usual fit to the colours of black bodies on a screen.
fn glow(kelvin: f32) -> Vec3 {
    let t = kelvin / 100.0;
    let red = match t <= 66.0 {
        true => 255.0,
        false => 329.698_73 * (t - 60.0).powf(-0.133_204_76),
    };
    let green = match t <= 66.0 {
        true => 99.470_8 * t.ln() - 161.119_57,
        false => 288.122_17 * (t - 60.0).powf(-0.075_514_85),
    };
    let blue = match t {
        t if t >= 66.0 => 255.0,
        t if t <= 19.0 => 0.0,
        t => 138.517_73 * (t - 10.0).ln() - 305.044_8,
    };
    let part = |v: f32| (v / 255.0).clamp(0.0, 1.0);
    let color = LinearRgba::from(Srgba::rgb(part(red), part(green), part(blue)));
    Vec3::new(color.red, color.green, color.blue)
}

pub(super) fn color(light: &LightSettings) -> Color {
    let [r, g, b] = light.color;
    let own = LinearRgba::from(Srgba::rgb(r, g, b));
    let glow = light.temperature.map_or(Vec3::ONE, glow);
    Color::linear_rgb(own.red * glow.x, own.green * glow.y, own.blue * glow.z)
}

/// Metres beyond which the light adds nothing visible.
fn range(lumens: f32) -> f32 {
    (lumens / (4.0 * PI * DIMMEST)).sqrt().clamp(1.0, 1000.0)
}

/// Give changed lights to the renderer.
fn show_lights(mut commands: Commands, lights: Query<(Entity, &SceneLight), Changed<SceneLight>>) {
    for (entity, light) in &lights {
        let light = &light.settings;
        let color = color(light);
        let mut entity = commands.entity(entity);
        entity.insert(match light.enabled {
            true => Visibility::Inherited,
            false => Visibility::Hidden,
        });
        match light.kind {
            LightKind::Point => entity.insert(PointLight {
                color,
                intensity: light.intensity,
                range: range(light.intensity),
                radius: light.radius,
                shadow_maps_enabled: light.shadows,
                ..default()
            }),
            LightKind::Spot => {
                let outer = (light.cone * 0.5).to_radians();
                entity.insert(SpotLight {
                    color,
                    intensity: light.intensity,
                    range: range(light.intensity),
                    radius: light.radius,
                    shadow_maps_enabled: light.shadows,
                    outer_angle: outer,
                    inner_angle: outer * (1.0 - light.blend),
                    ..default()
                })
            }
            #[cfg(target_arch = "wasm32")]
            LightKind::Directional => continue,
            #[cfg(not(target_arch = "wasm32"))]
            LightKind::Directional => entity.insert(DirectionalLight {
                color,
                illuminance: light.intensity,
                shadow_maps_enabled: light.shadows,
                ..default()
            }),
            LightKind::Area => entity.insert(RectLight {
                color,
                intensity: light.intensity,
                range: range(light.intensity),
                width: light.size[0],
                height: light.size[1],
            }),
        };
    }
}

/// WebGL permits one directional source in the engine's uniform block.
/// Give the native cascade to the sky or the oldest active sun. The light
/// atlas supplies all other suns without changing their document identity.
#[cfg(target_arch = "wasm32")]
fn primary_sun(
    mut commands: Commands,
    look: Res<SceneLook>,
    lights: Query<(Entity, Ref<SceneLight>, Has<DirectionalLight>)>,
) {
    let primary = if look.surroundings.kind == pentimento_ipc::SurroundingsKind::Sky {
        None
    } else {
        lights
            .iter()
            .filter(|(_, l, _)| l.settings.enabled && l.settings.kind == LightKind::Directional)
            .min_by_key(|(_, l, _)| l.id)
            .map(|(id, _, _)| id)
    };
    for (id, source, present) in &lights {
        if Some(id) == primary {
            if !present || source.is_changed() {
                commands.entity(id).insert(DirectionalLight {
                    color: color(&source.settings),
                    illuminance: source.settings.intensity,
                    shadow_maps_enabled: source.settings.shadows,
                    ..default()
                });
            }
        } else if present {
            commands.entity(id).remove::<DirectionalLight>();
        }
    }
}

/// The size of a light is one of its settings, so the scale handles do nothing to it.
fn keep_scale(mut lights: Query<&mut Transform, (With<SceneLight>, Changed<Transform>)>) {
    for mut transform in &mut lights {
        if transform.scale != Vec3::ONE {
            transform.scale = Vec3::ONE;
        }
    }
}

type Shown<'a> = (&'a SceneLight, &'a GlobalTransform, Has<Selected>);

/// Draw where lights are and what they shine at. The handles and pictures do not
/// know these lines, and brushes work without them.
fn draw_signs(
    mut gizmos: Gizmos,
    lights: Query<Shown>,
    camera: Query<&GlobalTransform, With<MainCamera>>,
) {
    let Ok(camera) = camera.single() else {
        return;
    };
    for (light, place, selected) in &lights {
        let at = place.translation();
        let size = at.distance(camera.translation()) * SIGN;
        let light = &light.settings;
        let color = match (selected, light.enabled) {
            (true, _) => Color::srgb(1.0, 0.6, 0.1),
            (false, true) => Color::srgb(1.0, 0.95, 0.6),
            (false, false) => Color::srgb(0.45, 0.45, 0.45),
        };
        let facing = Isometry3d::new(at, camera.rotation());
        gizmos.circle(facing, size * 0.45, color);
        let (forward, right, up) = (place.forward(), place.right(), place.up());
        match light.kind {
            LightKind::Point => {
                for step in 0..8 {
                    let (y, x) = (step as f32 * PI / 4.0).sin_cos();
                    let ray = camera.rotation() * Vec3::new(x, y, 0.0) * size;
                    gizmos.line(at + ray * 0.65, at + ray, color);
                }
                if selected && light.radius > 0.0 {
                    gizmos.circle(facing, light.radius, color.with_alpha(0.5));
                }
            }
            LightKind::Spot => {
                let length = if selected { size * 8.0 } else { size * 3.0 };
                let radius = (light.cone * 0.5).to_radians().tan() * length;
                // A wide cone is drawn shorter instead of enormous.
                let shrink = (length * 1.5 / radius).min(1.0);
                let (length, radius) = (length * shrink, radius * shrink);
                let end = at + forward * length;
                let turned = place.rotation();
                gizmos.circle(Isometry3d::new(end, turned), radius, color);
                for side in [*right, -*right, *up, -*up] {
                    gizmos.line(at, end + side * radius, color);
                }
            }
            LightKind::Directional => {
                for side in [Vec3::ZERO, *right, -*right, *up, -*up] {
                    let from = at + side * size * 0.8;
                    gizmos.line(from, from + forward * size * 3.0, color);
                }
            }
            LightKind::Area => {
                let size_of = Vec2::from(light.size);
                gizmos.rect(Isometry3d::new(at, place.rotation()), size_of, color);
                gizmos.line(at, at + forward * size * 3.0, color);
            }
        }
    }
}

/// How far along a pointer ray the sign of a light lies, if the ray meets it.
pub(crate) fn pick(ray: &Ray3d, light: &GlobalTransform) -> Option<f32> {
    let along = (light.translation() - ray.origin).dot(*ray.direction);
    let beside = light.translation().distance(ray.get_point(along));
    (along > 0.0 && beside <= along * SIGN * 1.1).then_some(along)
}

/// Where a new light goes: beside the camera, aimed at what the camera looks at.
pub(super) fn beside_camera(orbit: &crate::OrbitCamera, camera: &Transform) -> Transform {
    let toward = camera.back() * 0.7 + camera.left() * 0.6 + Vec3::Y * 0.8;
    let distance = (orbit.distance * 0.5).max(0.5);
    let at = orbit.target + toward.normalize() * distance;
    Transform::from_translation(at).looking_at(orbit.target, Vec3::Y)
}

fn highest_id(world: &mut World) -> u32 {
    use bevy::ecs::entity_disabling::Disabled;
    // Deleted lights can return through history.
    world
        .query::<(&SceneLight, Has<Disabled>)>()
        .iter(world)
        .map(|(l, _)| l.id)
        .max()
        .unwrap_or(0)
}

pub(super) fn check_ids(world: &mut World, count: usize) -> Result<(), String> {
    if count > 0 && count >= (u32::MAX - highest_id(world)) as usize {
        return Err("No light identifiers remain in this project".into());
    }
    Ok(())
}

/// Add a light to the scene. Its number is unique among the lights there are.
pub(super) fn spawn(
    world: &mut World,
    settings: LightSettings,
    slide: Option<Arc<Slide>>,
    name: String,
    place: Transform,
) -> Entity {
    let id = highest_id(world) + 1;
    let selectable = SceneLight::selection_id(id);
    let entity = world
        .spawn((
            SceneLight {
                id,
                settings,
                slide,
            },
            Name::new(name),
            place,
        ))
        .id();
    crate::selection::register(world, entity, selectable, false);
    entity
}

/// Focus on what the next click meets, instead of selecting it.
pub(super) fn pick_focus(
    mut look: ResMut<SceneLook>,
    mut clicks: ResMut<Messages<crate::picking::clicks::SceneClick>>,
    cameras: Query<&GlobalTransform, With<MainCamera>>,
    gizmo: Res<GizmoState>,
    mut commands: Commands,
) {
    if !gizmo.always_visible {
        look.picking_focus = false;
        return;
    }
    let met = clicks.drain().find_map(|click| click.position);
    let (Some(met), Ok(camera)) = (met, cameras.single()) else {
        return;
    };
    // Lenses are sharp on a plane, not on a sphere around the camera.
    let depth = (met - camera.translation()).dot(*camera.forward());
    look.picking_focus = false;
    commands.queue(move |world: &mut World| super::commands::focus_at(world, depth));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_and_cool_light_have_their_colors() {
        let (candle, noon, shade) = (glow(1900.0), glow(6600.0), glow(12_000.0));
        assert!(
            candle.x > 0.99 && candle.y < 0.4 && candle.z < 0.05,
            "{candle}"
        );
        assert!(noon.min_element() > 0.93, "{noon}");
        assert!(shade.z > 0.99 && shade.x < 0.6, "{shade}");
        let mut light = LightSettings::new(LightKind::Point);
        assert_eq!(color(&light), Color::linear_rgb(1.0, 1.0, 1.0));
        light.temperature = Some(1900.0);
        light.color = [0.0, 1.0, 0.0];
        let tinted = color(&light).to_linear();
        assert_eq!(tinted.red, 0.0);
        assert!((tinted.green - candle.y).abs() < 1.0e-6);
    }

    #[test]
    fn values_outside_their_range_are_refused() {
        let light = LightSettings::new(LightKind::Spot);
        validate(&light).unwrap();
        let wrong: [fn(&mut LightSettings); 6] = [
            |l| l.intensity = f32::NAN,
            |l| l.intensity = -1.0,
            |l| l.color[1] = 2.0,
            |l| l.temperature = Some(0.0),
            |l| l.cone = 180.0,
            |l| l.size[0] = 0.0,
        ];
        for change in wrong {
            let mut light = light.clone();
            change(&mut light);
            assert!(validate(&light).is_err());
        }
    }

    #[test]
    fn a_sign_is_found_near_the_pointer_only() {
        let light = GlobalTransform::from_xyz(0.0, 0.0, -10.0);
        let ray = |x: f32| Ray3d::new(Vec3::X * x, Dir3::NEG_Z);
        assert_eq!(pick(&ray(0.1), &light), Some(10.0));
        assert_eq!(pick(&ray(0.5), &light), None);
        let behind = GlobalTransform::from_xyz(0.0, 0.0, 10.0);
        assert_eq!(pick(&ray(0.0), &behind), None);
    }
}
