//! World-space sources shared by the offline renderer and indirect lighting.
//! The snapshot owns the parameters. It borrows no engine resources while tracing.
use super::light_pattern::sampling::{Fields, Projection};
use super::{Environment, Panorama, SceneLight, SceneLook, lights, medium, studio, surroundings};
use bevy::prelude::*;
use pentimento_ipc::{LightKind, LightSettings, LightingSettings, SurroundingsKind};
use pentimento_renderer::table;
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

pub(crate) struct Source {
    place: Transform,
    color: Vec3,
    light: LightSettings,
    projection: Option<Projection>,
}

pub(crate) struct Sample {
    pub direction: Vec3,
    pub distance: f32,
    /// Light incident on a surface facing directly toward this source.
    pub irradiance: Vec3,
    pub shadows: bool,
}

impl Source {
    fn new(place: Transform, light: LightSettings, projection: Option<Projection>) -> Self {
        let color = Vec3::from_array(lights::color(&light).to_linear().to_f32_array_no_alpha());
        Self {
            place,
            light,
            color,
            projection,
        }
    }

    /// The lamp as data. `glow` is how much of a directional one haze shows.
    fn table(&self, glow: f32) -> table::Lamp {
        let s = &self.light;
        let (at, forward) = (self.place.translation, *self.place.forward());
        let light = self.color * s.intensity;
        let round = match s.radius > 0. {
            true => table::LampShape::Ball {
                center: at,
                radius: s.radius,
            },
            false => table::LampShape::Point { at },
        };
        let (shape, share) = match s.kind {
            LightKind::Directional => {
                let toward = *self.place.back();
                (table::LampShape::Directional { toward }, 1.)
            }
            LightKind::Area => {
                // Their cross product points where the light goes.
                let shape = table::LampShape::Rectangle {
                    center: at,
                    u: self.place.rotation * Vec3::Y * s.size[1],
                    v: self.place.rotation * Vec3::X * s.size[0],
                };
                (shape, PI.recip())
            }
            _ => (round, (4. * PI).recip()),
        };
        let outer = (s.cone * 0.5).to_radians();
        table::Lamp {
            shape,
            energy: light * share,
            cone: (s.kind == LightKind::Spot).then(|| table::Cone {
                direction: forward,
                cos_inner: (outer * (1. - s.blend)).cos(),
                cos_outer: outer.cos(),
                squared: true,
            }),
            projection: self.projection.as_ref().map(Projection::table),
            shadows: s.shadows,
            glow: match s.kind {
                LightKind::Directional => light * glow / (4. * PI),
                _ => Vec3::ZERO,
            },
        }
    }

    /// Whether a ray could meet the lamp. Others are points or infinitely far.
    pub(crate) fn is_extended(&self) -> bool {
        match self.light.kind {
            LightKind::Area => true,
            LightKind::Directional => false,
            _ => self.light.radius > 0.,
        }
    }

    /// What a ray finds that meets an extended lamp. Its light is what `sample` returns
    /// for this place.
    pub(crate) fn along(&self, at: Vec3, direction: Vec3) -> Option<Sample> {
        let center = self.place.translation - at;
        let jitter = if self.light.kind == LightKind::Area {
            let away = *self.place.back();
            let slope = direction.dot(away);
            let distance = center.dot(away) / slope;
            if slope <= 0. || !(distance > 0. && distance.is_finite()) {
                return None;
            }
            let local = self.place.rotation.inverse() * (direction * distance - center);
            let share = local.truncate() / Vec2::from_array(self.light.size) + 0.5;
            (share.cmpge(Vec2::ZERO) & share.cmple(Vec2::ONE))
                .all()
                .then_some(share)?
        } else {
            // A disc that faces the point.
            let axis = center.try_normalize()?;
            let slope = direction.dot(axis);
            if slope <= 0. {
                return None;
            }
            let offset = direction * (center.length() / slope) - center;
            let share = offset.length() / self.light.radius;
            if share > 1. {
                return None;
            }
            let (u, v) = axis.any_orthonormal_pair();
            Vec2::new(offset.dot(u).atan2(offset.dot(v)) / TAU, share * share)
        };
        self.sample(at, jitter)
    }

    /// How likely `sample` is to choose a direction, per solid angle, for a lamp that is
    /// extended.
    pub(crate) fn density(&self, at: Vec3, sample: &Sample) -> f32 {
        let (facing, area) = if self.light.kind == LightKind::Area {
            let facing = sample.direction.dot(*self.place.back());
            (facing, self.light.size[0] * self.light.size[1])
        } else {
            let axis = (self.place.translation - at).normalize_or_zero();
            let area = PI * self.light.radius.powi(2);
            (sample.direction.dot(axis), area)
        };
        sample.distance.powi(2) / (facing * area).max(1e-12)
    }

    /// One sample uniformly distributed over the lamp, with inverse probability
    /// folded into its irradiance. A directional source has no finite endpoint.
    pub(crate) fn sample(&self, at: Vec3, jitter: Vec2) -> Option<Sample> {
        let s = &self.light;
        let toward = *self.place.back();
        let (direction, distance, weight) = if s.kind == LightKind::Directional {
            (toward, f32::INFINITY, 1.)
        } else {
            let center = self.place.translation - at;
            let delta = if s.kind == LightKind::Area {
                let xy = Vec2::from_array(s.size) * (jitter - Vec2::splat(0.5));
                center + self.place.rotation * xy.extend(0.)
            } else if s.radius > 0. {
                let (u, v) = center.try_normalize()?.any_orthonormal_pair();
                let (a, b) = (jitter.x * TAU).sin_cos();
                center + s.radius * jitter.y.sqrt() * (a * u + b * v)
            } else {
                center
            };
            let distance = delta.length();
            let direction = delta.try_normalize()?;
            let facing = direction.dot(toward);
            let weight = match s.kind {
                LightKind::Area => facing.max(0.) / PI,
                LightKind::Spot => {
                    let outer = (s.cone * 0.5).to_radians();
                    let inner = outer * (1. - s.blend);
                    let fade = ((facing - outer.cos()) / (inner.cos() - outer.cos()).max(1e-6))
                        .clamp(0., 1.);
                    fade * fade / (4. * PI)
                }
                _ => 1. / (4. * PI),
            };
            (direction, distance, weight / distance.powi(2).max(1e-10))
        };
        if weight <= 0. {
            return None;
        }
        let pattern = self.projection.as_ref().map_or(Vec3::ONE, |p| p.at(at));
        Some(Sample {
            direction,
            distance,
            irradiance: self.color * s.intensity * weight * pattern,
            shadows: s.shadows,
        })
    }
}

enum SurroundingLight {
    File(Arc<Panorama>),
    Studio(Environment),
    Sky(surroundings::Sky),
}

pub(crate) struct Illumination {
    pub(crate) canvases: Vec<crate::export::tracer::canvases::Canvas>,
    pub(crate) exposure_unit: f32,
    pub sources: Vec<Source>,
    /// Radiance of scene white for unlit and MaterialX colors.
    pub(crate) unit: f32,
    around: SurroundingLight,
    tint: f32,
    rotation: Quat,
    background: Option<Vec3>,
    blur: f32,
    medium: Option<medium::Numbers>,
}

pub(crate) struct Setup {
    placed: Vec<(SceneLight, Transform)>,
    look: SceneLook,
    sky: LightingSettings,
    /// Without the light of the surroundings.
    dark: bool,
}

impl Setup {
    pub(crate) fn capture(world: &mut World) -> Self {
        let mut placed = world
            .query::<(&SceneLight, &Transform)>()
            .iter(world)
            .filter(|(light, _)| light.settings.enabled && light.settings.intensity > 0.)
            .map(|(light, place)| (light.clone(), *place))
            .collect::<Vec<_>>();
        placed.sort_unstable_by_key(|(light, _)| light.id);
        Self {
            placed,
            look: world
                .get_resource::<SceneLook>()
                .cloned()
                .unwrap_or_default(),
            sky: world
                .get_resource::<crate::SceneLighting>()
                .map(|s| s.settings.clone())
                .unwrap_or_default(),
            dark: false,
        }
    }

    /// The lights in the order in which the tracer numbers them. The sun of the sky
    /// follows them.
    pub(crate) fn lights(&self) -> impl Iterator<Item = &SceneLight> {
        self.placed.iter().map(|(light, _)| light)
    }

    /// Leave out all lights but some.
    pub(crate) fn only(&mut self, solo: &pentimento_ipc::Solo) {
        self.placed
            .retain(|(light, _)| solo.lights.contains(&light.id));
        self.dark = !solo.surroundings;
    }

    /// Time-average moving patterns for diffuse transport. The caustic
    /// generator conserves energy. A picture contributes its mean colour.
    pub(crate) fn indirect(mut self) -> Illumination {
        for (light, _) in &mut self.placed {
            if let Some(pattern) = light.settings.pattern.take()
                && pattern.kind == pentimento_ipc::LightPatternKind::Picture
                && let Some(slide) = &light.slide
            {
                let filter = Vec3::ONE.lerp(slide.mean(), pattern.strength);
                let own = Vec3::from_array(light.settings.color.map(Srgba::gamma_function));
                light.settings.color = (own * filter).to_array().map(Srgba::gamma_function_inverse);
            }
        }
        self.prepare(0., true)
    }

    pub(crate) fn prepare(self, seconds: f32, photometric: bool) -> Illumination {
        let Self {
            placed,
            look,
            sky,
            dark,
        } = self;
        let mut fields = Fields::default();
        let mut sources = Vec::new();
        for (light, place) in placed {
            let projection = fields.project(&light, &place, seconds);
            sources.push(Source::new(place, light.settings, projection));
        }
        let of = &look.surroundings;
        // Studio panoramas use a white point near one. Use the viewport's
        // illuminance scale for shots exposed in EV100.
        let unit = if photometric { surroundings::WHITE } else { 1. };
        let brightness = if dark { 0. } else { of.brightness * unit };
        let around = if let Some(sky) = studio::studio(of.kind) {
            SurroundingLight::Studio(sky)
        } else if let Some(image) = look.panorama.filter(|_| of.kind == SurroundingsKind::Image) {
            SurroundingLight::File(image)
        } else {
            natural_light(&sky, &mut sources, brightness)
        };
        Illumination {
            canvases: Vec::new(),
            exposure_unit: 1.,
            sources,
            unit,
            around,
            tint: brightness,
            rotation: surroundings::rotation(of, 0.).inverse(),
            background: (!of.background && !dark).then(|| {
                Vec3::from_array(
                    surroundings::background_color(of)
                        .to_linear()
                        .to_f32_array_no_alpha(),
                ) * unit
            }),
            blur: of.blur,
            medium: look.medium.as_ref().map(medium::Numbers::of),
        }
    }
}

impl Illumination {
    /// All light as data, for a tracer on the GPU.
    pub(crate) fn table(&self) -> Result<table::LightTable, String> {
        let glow = self.medium.as_ref().map_or(0., |m| m.glow);
        let panorama = match &self.around {
            SurroundingLight::Studio(env) => env.table(),
            SurroundingLight::File(env) => env.light.table(),
            SurroundingLight::Sky(sky) => {
                // Fine enough for the horizon, where the ground begins at once.
                let size = [2048, 1024];
                let looks = |i| super::environment::direction(size, i % size[0], i / size[0]);
                let texels = (0..size[0] * size[1]).into_par_iter();
                table::Picture {
                    width: size[0],
                    height: size[1],
                    pixels: table::Pixels::Linear(texels.map(|i| sky.at(looks(i))).collect()),
                    repeats: false,
                }
            }
        };
        let (canvases, canvas_pictures) = crate::export::tracer::canvases::table(&self.canvases)?;
        Ok(table::LightTable {
            lamps: self.sources.iter().map(|s| s.table(glow)).collect(),
            surroundings: table::Surroundings {
                panorama,
                turn: Mat3::from_quat(self.rotation),
                tint: self.tint,
                background: self.background,
                blur: self.blur,
            },
            haze: self.medium.as_ref().map(|m| table::Haze {
                extinction: m.extinction,
                start: m.start,
                color: match m.own > 0. {
                    true => m.color * m.own * self.tint,
                    false => m.color,
                },
                own: m.own > 0.,
                scattering: m.scattering,
            }),
            canvases,
            canvas_pictures,
            unit: self.unit,
            exposure_unit: self.exposure_unit,
        })
    }

    pub(crate) fn environment(&self, dir: Vec3, primary: bool, jitter: Vec2) -> Vec3 {
        let mut dir = self.rotation * dir;
        if primary {
            if let Some(fixed) = self.background {
                return fixed;
            }
            if self.blur > 0. {
                let (s, c) = (jitter.x * TAU).sin_cos();
                let (a, b) = dir.any_orthonormal_pair();
                let radius = (-2. * (1. - jitter.y).max(1e-6).ln()).sqrt() * self.blur;
                dir = (dir + (s * a + c * b) * radius).normalize_or_zero();
            }
        }
        let illumination = match &self.around {
            SurroundingLight::Studio(env) => env.at(dir),
            SurroundingLight::File(env) => env.light.at(dir),
            SurroundingLight::Sky(sky) => sky.at(dir),
        };
        illumination * self.tint
    }

    /// Beer-Lambert extinction with single scattering on a segment that the camera sees.
    /// `before` is how far the path came already.
    pub(crate) fn through_medium(&self, dir: Vec3, before: f32, length: f32) -> (Vec3, Vec3) {
        let Some(m) = &self.medium else {
            return (Vec3::ONE, Vec3::ZERO);
        };
        let distance = (before + length - m.start).max(0.) - (before - m.start).max(0.);
        let keep = (-m.extinction * distance).exp();
        let mut haze = if m.own > 0. {
            m.color * m.own * self.tint
        } else {
            m.color * self.environment(dir, false, Vec2::ZERO)
        };
        for light in &self.sources {
            if light.light.kind == LightKind::Directional {
                let facing = dir.dot(*light.place.back()).max(0.);
                haze +=
                    light.color * (light.light.intensity * m.glow / (4. * PI) * facing.powi(32));
            }
        }
        (keep, (Vec3::ONE - keep) * m.scattering * haze)
    }
}

fn natural_light(
    sky: &LightingSettings,
    sources: &mut Vec<Source>,
    brightness: f32,
) -> SurroundingLight {
    let sky = surroundings::Sky::new(sky);
    let power = sky.beam.max_element();
    if power > 0. && brightness > 0. {
        let mut light = LightSettings::new(LightKind::Directional);
        light.intensity = power * (brightness / surroundings::WHITE);
        light.color = (sky.beam / power)
            .to_array()
            .map(Srgba::gamma_function_inverse);
        sources.push(Source::new(sky.sun, light, None));
    }
    SurroundingLight::Sky(sky)
}
