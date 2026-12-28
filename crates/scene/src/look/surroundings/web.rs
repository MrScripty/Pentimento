//! WebGL has no compute passes for Bevy's atmosphere. Integrate a small
//! panorama on the CPU, then use the same diffuse and specular filters as
//! native studio environments. The original panorama stays in the project.
use super::{Sky, Turned, WHITE, background_color, rotation};
use crate::look::{Panorama, SceneLook, environment::Environment, reflections, studio};
use crate::{MainCamera, OrbitCamera, SceneLighting, SunLight};
use bevy::camera::Hdr;
use bevy::light::{CascadeShadowConfig, EnvironmentMapLight, GlobalAmbientLight, Skybox};
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapter;
use pentimento_ipc::{LightingSettings, SurroundingsKind};
use std::sync::Arc;

pub(in crate::look) struct SurroundingsPlugin;
impl Plugin for SurroundingsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            (show, shadow_range).before(TransformSystems::Propagate),
        );
    }
}

/// WebGL has only one cascade. Cover the working area around the orbit target
/// instead of spreading all available samples over the desktop far cascade.
fn shadow_range(
    cameras: Query<&OrbitCamera, With<MainCamera>>,
    mut suns: Query<&mut CascadeShadowConfig, With<SunLight>>,
) {
    let Ok(camera) = cameras.single() else { return };
    let distance = (1.5 * camera.distance).max(10.);
    for mut shadow in &mut suns {
        if shadow.bounds.len() == 1 && shadow.bounds[0] != distance {
            shadow.bounds[0] = distance;
        }
    }
}

struct Maps {
    kind: SurroundingsKind,
    panorama: Option<Arc<Panorama>>,
    settings: LightingSettings,
    blur: f32,
    light: EnvironmentMapLight,
    background: Handle<Image>,
}

impl Maps {
    fn matches(&self, look: &SceneLook, settings: &LightingSettings) -> bool {
        let of = &look.surroundings;
        self.kind == of.kind
            && self.blur == of.blur
            && match of.kind {
                SurroundingsKind::Sky => self.settings == *settings,
                SurroundingsKind::Image => self
                    .panorama
                    .as_ref()
                    .zip(look.panorama.as_ref())
                    .is_some_and(|(a, b)| Arc::ptr_eq(a, b)),
                _ => true,
            }
    }
}

#[allow(clippy::too_many_arguments)]
fn show(
    mut commands: Commands,
    look: Res<SceneLook>,
    sky_settings: Res<SceneLighting>,
    turned: Res<Turned>,
    mut images: ResMut<Assets<Image>>,
    mut maps: Local<Option<Maps>>,
    mut ambient: ResMut<GlobalAmbientLight>,
    mut cameras: Query<(Entity, &mut Camera), With<MainCamera>>,
    mut suns: Query<(&mut Visibility, &mut DirectionalLight, &mut Transform), With<SunLight>>,
    adapter: Option<Res<RenderAdapter>>,
) {
    if maps.is_some() && !look.is_changed() && !sky_settings.is_changed() && !turned.is_changed() {
        return;
    }
    let settings = &sky_settings.settings;
    let of = &look.surroundings;
    let outdoors = of.kind == SurroundingsKind::Sky;
    let sky = Sky::new(settings);
    let position = sky.sun;
    let beam = sky.beam;
    if maps
        .as_ref()
        .is_none_or(|made| !made.matches(&look, settings))
    {
        let panorama = look
            .panorama
            .clone()
            .filter(|_| of.kind == SurroundingsKind::Image);
        let made;
        let env = if let Some(file) = &panorama {
            &file.light
        } else {
            made = studio::studio(of.kind)
                .unwrap_or_else(|| Environment::draw(256, |dir| sky.at(dir)));
            &made
        };
        let filtered = reflections::lighting(env);
        let background = images.add(env.cube(of.blur * 0.35));
        *maps = Some(Maps {
            kind: of.kind,
            panorama,
            settings: settings.clone(),
            blur: of.blur,
            light: EnvironmentMapLight {
                diffuse_map: images.add(filtered.diffuse),
                specular_map: images.add(filtered.specular),
                ..default()
            },
            background,
        });
    }
    let made = maps.as_ref().expect("prepared above");
    ambient.brightness = 0.;
    for (mut visibility, mut sun, mut place) in &mut suns {
        visibility.set_if_neq(if outdoors {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        place.set_if_neq(position);
        sun.illuminance = beam.max_element() * of.brightness;
        let tint = beam / beam.max_element().max(1.);
        sun.color = Color::linear_rgb(tint.x, tint.y, tint.z);
    }
    let mut light = made.light.clone();
    light.rotation = rotation(of, turned.0);
    light.intensity = of.brightness * WHITE;
    let hdr = adapter.is_some_and(|card| {
        let format = card.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
        format
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT)
            && format
                .flags
                .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
    });
    for (id, mut camera) in &mut cameras {
        let mut camera_components = commands.entity(id);
        if hdr {
            camera_components.insert((Hdr, Msaa::Off));
        }
        camera_components.insert(light.clone());
        if of.background {
            camera.clear_color = ClearColorConfig::Default;
            camera_components.insert(Skybox {
                image: Some(made.background.clone()),
                rotation: light.rotation,
                brightness: light.intensity,
            });
        } else {
            camera.clear_color = ClearColorConfig::Custom(background_color(of));
            camera_components.remove::<Skybox>();
        }
    }
}
