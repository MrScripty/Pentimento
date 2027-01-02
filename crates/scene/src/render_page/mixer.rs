//! The Light Mixer: a captured view whose lights are balanced without tracing again, and
//! giving that balance to the lights of the scene.
use super::worker::{Capture, Shot};
use super::{Live, RenderPage, Stale};
use crate::export::tracer::Lighting;
use crate::look::arrangement::Arrangement;
use crate::look::{self, SceneLight, SceneLook};
use bevy::prelude::*;
use pentimento_ipc::{LightGain, LightMix, LightSettings, MixedLight, MixerState};
use pentimento_renderer as render;

const MOST_SAMPLES: u32 = 4096;

/// A light of the capture, in the order of the tracer.
#[derive(Clone)]
pub(super) struct Lamp {
    pub of: MixedLight,
    /// Linear Rec.709, without its intensity.
    color: Vec3,
}

#[cfg(test)]
impl Lamp {
    pub fn new(id: u32, color: Vec3) -> Self {
        let of = MixedLight {
            id,
            name: String::new(),
            group: None,
        };
        Self { of, color }
    }
}

pub(super) struct Mixer {
    pub state: MixerState,
    samples: u32,
    /// Whether the screen shows a part of the picture, which is not what gets mixed.
    part: bool,
    /// The view that was captured, once the worker was asked for it.
    shot: Option<Shot>,
    /// The worker does not have the balance yet.
    unsent: bool,
    /// What the scene changed since is told apart from what it changed before.
    stale: Stale,
}

impl Mixer {
    pub fn is_captured(&self) -> bool {
        self.shot.is_some()
    }

    /// Ask for the picture once more, after another view was on the screen.
    pub fn show_again(&mut self) {
        self.unsent = true;
    }
}

/// All that a gain does to the light of a lamp, in linear Rec.709.
fn tint(gain: &LightGain) -> Vec3 {
    if !gain.enabled {
        return Vec3::ZERO;
    }
    let own = Vec3::from(gain.tint).map(pentimento_color::srgb_to_linear);
    let glow = gain
        .temperature
        .map_or(Vec3::ONE, pentimento_color::temperature_rec709);
    own * glow * gain.strength
}

fn tint_of(mix: &LightMix, light: &MixedLight) -> Vec3 {
    let group = light.group.as_ref().map(|name| mix.of_group(name));
    tint(&mix.of_light(light.id)) * group.map_or(Vec3::ONE, |gain| tint(&gain))
}

/// The balance as gains of the traced sources, whose channels are not those of Rec.709.
/// They give what the lights would after `apply`.
pub(super) fn gains(
    mix: &LightMix,
    lamps: &[Lamp],
    sources: usize,
    space: render::ColorSpace,
) -> render::LightMix {
    let mut next = render::LightMix {
        exposure_stops: mix.exposure,
        ..Default::default()
    };
    let matrix = space.from_rec709();
    let mut set = |name: String, gain: Vec3| {
        if gain != Vec3::ONE {
            next.sources.insert(name, gain.to_array());
        }
    };
    set("environment".into(), Vec3::splat(mix.surroundings));
    set("emission".into(), Vec3::splat(mix.glow));
    for (i, lamp) in lamps.iter().enumerate() {
        let (before, after) = (
            matrix * lamp.color,
            matrix * (lamp.color * tint_of(mix, &lamp.of)),
        );
        let gain = after / before.max(Vec3::splat(1e-12));
        set(format!("lamp_{i}"), gain.max(Vec3::ZERO));
    }
    // The sky adds a sun after the lights of the scene.
    for i in lamps.len()..sources.saturating_sub(2) {
        set(format!("lamp_{i}"), Vec3::splat(mix.surroundings));
    }
    next
}

/// Balance the lights themselves.
fn balanced(light: &LightSettings, tint: Vec3) -> LightSettings {
    let mut next = light.clone();
    let brighter = tint.max_element();
    if brighter <= 0. {
        next.enabled = false;
        return next;
    }
    let own = Vec3::from(light.color).map(pentimento_color::srgb_to_linear);
    next.intensity *= brighter;
    next.color = (own * tint / brighter)
        .to_array()
        .map(|v| Srgba::gamma_function_inverse(v).clamp(0., 1.));
    next
}

fn lamps(world: &mut World, light: &Lighting) -> Vec<Lamp> {
    let mut names = world.query::<(&SceneLight, &Name)>();
    let named: Vec<_> = names
        .iter(world)
        .map(|(light, name)| (light.id, name.to_string()))
        .collect();
    let name = |id| named.iter().find(|n| n.0 == id).map(|n| n.1.clone());
    light
        .lights()
        .map(|light| Lamp {
            of: MixedLight {
                id: light.id,
                name: name(light.id).unwrap_or_default(),
                group: light.settings.group.clone(),
            },
            color: Vec3::from_array(
                look::light_color(&light.settings)
                    .to_linear()
                    .to_f32_array_no_alpha(),
            ),
        })
        .collect()
}

pub(super) fn open(page: &mut RenderPage, samples: u32) -> Result<(), String> {
    if !(1..=MOST_SAMPLES).contains(&samples) {
        return Err(format!("A capture takes 1 to {MOST_SAMPLES} samples."));
    }
    if !page.view.traced {
        return Err("Show the traced view first.".into());
    }
    // Every light is captured, and the mixer mutes them itself.
    if page.solo.take().is_some() {
        page.stale.light = true;
    }
    let part = page.view.pass.take().is_some();
    let mix = page.mixer.take().map(|m| m.state.mix).unwrap_or_default();
    page.mixer = Some(Mixer {
        state: MixerState {
            mix,
            ..Default::default()
        },
        samples,
        part,
        shot: None,
        unsent: true,
        stale: Stale::default(),
    });
    Ok(())
}

pub(super) fn set(page: &mut RenderPage, mix: &LightMix) -> Result<(), String> {
    mix.validate()?;
    let mixer = page.mixer.as_mut().ok_or("The Light Mixer is not open.")?;
    if mixer.state.mix != *mix {
        mixer.state.mix.clone_from(mix);
        mixer.unsent = true;
    }
    Ok(())
}

/// Trace again. What changed meanwhile is taken over then.
pub(super) fn close(page: &mut RenderPage) {
    let Some(mixer) = page.mixer.take() else {
        return;
    };
    page.stale.objects |= mixer.stale.objects;
    page.stale.looks |= mixer.stale.looks;
    page.stale.light |= mixer.stale.light;
    if let Some(live) = &mut page.live {
        live.worker.stop_mixing();
        live.sent = None;
    }
}

pub(super) fn apply(world: &mut World) -> Result<(), String> {
    let page = world.resource::<RenderPage>();
    let mixer = page.mixer.as_ref().ok_or("The Light Mixer is not open.")?;
    if !mixer.state.ready {
        return Err("Wait for the capture first.".into());
    }
    let state = mixer.state.clone();
    let mut query = world.query::<(Entity, &SceneLight)>();
    let mut changed = Vec::new();
    for (entity, light) in query.iter(world) {
        let Some(of) = state.lights.iter().find(|l| l.id == light.id) else {
            continue;
        };
        let tint = tint_of(&state.mix, of);
        if tint != Vec3::ONE {
            let mut next = light.clone();
            next.settings = balanced(&light.settings, tint);
            look::validate_light(&next.settings)
                .map_err(|_| format!("\"{}\" would become too bright.", of.name))?;
            changed.push((entity, next));
        }
    }
    let mut look = world.resource::<SceneLook>().clone();
    look.surroundings.brightness *= state.mix.surroundings;
    look.view.exposure -= state.mix.exposure;
    look::validate_look(&look)?;
    Arrangement::change(world, |world| {
        for (entity, light) in changed {
            world.entity_mut(entity).insert(light);
        }
        *world.resource_mut::<SceneLook>() = look;
    });
    close(&mut world.resource_mut::<RenderPage>());
    Ok(())
}

/// Bring capture, balance and picture together while the mixer is open.
pub(super) fn follow(
    world: &mut World,
    page_stale: &mut Stale,
    mixer: &mut Mixer,
    live: &mut Live,
    shot: &Shot,
) -> Result<(), String> {
    let Some(of) = &mixer.shot else {
        if std::mem::take(&mut mixer.part) {
            super::show::hide(world);
        }
        // Lights may have changed since the worker got them.
        let light = Lighting::capture(world)?;
        let lamps = lamps(world, &light);
        mixer.state.lights = lamps.iter().map(|l| l.of.clone()).collect();
        live.worker.light(light, shot.settings.clone());
        page_stale.light = false;
        let mut shot = shot.clone();
        shot.settings.samples = mixer.samples;
        live.worker.capture(Capture {
            shot: shot.clone(),
            lamps,
            mix: mixer.state.mix.clone(),
        });
        mixer.unsent = false;
        live.sent = None;
        mixer.shot = Some(shot);
        return Ok(());
    };
    mixer.stale.objects |= std::mem::take(&mut page_stale.objects);
    mixer.stale.looks |= std::mem::take(&mut page_stale.looks);
    mixer.stale.light |= std::mem::take(&mut page_stale.light);
    let exposed = of.settings.exposure == shot.settings.exposure;
    mixer.state.outdated = mixer.stale != Stale::default() || !exposed;
    let same = of.sees_like(shot);
    // A picture that was hidden is asked for again.
    mixer.unsent |= mixer.state.moved && same;
    mixer.state.moved = !same;
    if mixer.unsent && mixer.state.ready {
        live.worker.mix(mixer.state.mix.clone());
        mixer.unsent = false;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pentimento_ipc::LightKind;

    fn light() -> LightSettings {
        LightSettings {
            color: [0.9, 0.5, 0.2],
            temperature: Some(4000.),
            ..LightSettings::new(LightKind::Point)
        }
    }

    fn color(light: &LightSettings) -> Vec3 {
        Vec3::from_array(look::light_color(light).to_linear().to_f32_array_no_alpha())
    }

    #[test]
    fn the_lights_give_what_the_mixer_showed() {
        let settings = light();
        let of = MixedLight {
            id: 4,
            name: "Key".into(),
            group: Some("Warm".into()),
        };
        let lamp = Lamp {
            of: of.clone(),
            color: color(&settings),
        };
        let mut mix = LightMix::default();
        mix.set_light(
            4,
            LightGain {
                strength: 3.,
                tint: [0.2, 0.8, 1.],
                ..Default::default()
            },
        );
        mix.set_group(
            "Warm",
            LightGain {
                strength: 0.5,
                temperature: Some(2700.),
                ..Default::default()
            },
        );
        mix.surroundings = 2.;
        let space = render::ColorSpace::AcesCg;
        let gains = gains(&mix, &[lamp], 4, space);
        let next = balanced(&settings, tint_of(&mix, &of));
        let matrix = space.from_rec709();
        let shown =
            matrix * color(&settings) * settings.intensity * Vec3::from(gains.sources["lamp_0"]);
        let given = matrix * color(&next) * next.intensity;
        assert!(
            (shown / given - 1.).abs().max_element() < 1e-3,
            "{shown} {given}"
        );
        look::validate_light(&next).unwrap();
        // The sun belongs to the surroundings, and what did not change is not named.
        assert_eq!(gains.sources["lamp_1"], [2.; 3]);
        assert!(!gains.sources.contains_key("emission"));
    }

    #[test]
    fn a_muted_light_keeps_its_values() {
        let settings = light();
        let off = balanced(&settings, Vec3::ZERO);
        assert!(!off.enabled);
        assert_eq!(off.intensity, settings.intensity);
        assert_eq!(off.color, settings.color);
    }
}
