//! Words and numbers of lights, surroundings and the camera.
use pentimento_ipc::{LightKind, MediumKind, SceneLightInfo, SurroundingsKind, ToneMapping};

pub const BOUNCE_HINT: &str =
    "Preview one diffuse bounce between surfaces. Rebuilds after edits stop.";

pub fn bounce_notice(status: pentimento_ipc::BounceStatus) -> Option<&'static str> {
    use pentimento_ipc::BounceStatus::*;
    match status {
        Baking => Some("Calculating bounced light…"),
        Failed => Some("Could not update bounced light. Try a smaller grid."),
        Unavailable => Some(
            "This device cannot preview bounced light. Use the path tracer for indirect lighting.",
        ),
        Off | Ready => None,
    }
}

/// Height in millimetres of a 35 mm film picture, which focal lengths refer to.
const FILM: f32 = 24.0;

/// Focal length in millimetres for a view of so many degrees from below to above.
pub fn focal_length(degrees: f32) -> f32 {
    FILM / 2.0 / (degrees.to_radians() / 2.0).tan()
}
pub fn field_of_view(millimetres: f32) -> f32 {
    (2.0 * (FILM / 2.0 / millimetres).atan()).to_degrees()
}

/// Hours since midnight as on a clock.
pub fn clock(hours: f32) -> String {
    let minutes = (hours * 60.0).round() as i32;
    let minutes = minutes.rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

pub const LIGHTS: [(LightKind, &str); 4] = [
    (LightKind::Point, "Point: in all directions"),
    (LightKind::Spot, "Spot: a cone"),
    (
        LightKind::Directional,
        "Directional: parallel, like the sun",
    ),
    (LightKind::Area, "Area: a soft rectangle"),
];
/// Area lights that cast shadows at once; the renderer has the same number.
pub const MOST_SHADOWED: usize = 16;

/// What to tell when more area lights should cast shadows than can.
pub fn too_many_shadows(lights: &[SceneLightInfo]) -> Option<String> {
    let casts = |light: &&SceneLightInfo| {
        let light = &light.light;
        light.kind == LightKind::Area && light.enabled && light.shadows
    };
    let count = lights.iter().filter(casts).count();
    (count > MOST_SHADOWED).then(|| {
        format!(
            "{count} area lights have shadows switched on, but only {MOST_SHADOWED} can cast \
             them at once: those that light the middle of the view most. To choose yourself, \
             switch off the shadows of others."
        )
    })
}
/// Surroundings that need no file.
pub const SURROUNDINGS: [(SurroundingsKind, &str); 4] = [
    (SurroundingsKind::Sky, "Sky and sun"),
    (SurroundingsKind::ThreePoint, "Studio: three lamps"),
    (SurroundingsKind::SoftBox, "Studio: soft box above"),
    (SurroundingsKind::Rim, "Studio: light from behind"),
];
/// What can fill the scene, with none first.
pub const MEDIUMS: [(Option<MediumKind>, &str); 5] = [
    (None, "None"),
    (Some(MediumKind::ClearWater), "Clear water"),
    (Some(MediumKind::MurkyWater), "Murky water"),
    (Some(MediumKind::Mist), "Mist"),
    (Some(MediumKind::Dust), "Dust"),
];
pub const TONES: [(ToneMapping, &str); 6] = [
    (ToneMapping::Aces, "Colors: film (ACES)"),
    (ToneMapping::AgX, "Colors: soft film (AgX)"),
    (ToneMapping::Filmic, "Colors: Blender filmic"),
    (ToneMapping::Neutral, "Colors: neutral, for products"),
    (ToneMapping::Reinhard, "Colors: Reinhard"),
    (ToneMapping::None, "Colors: unchanged"),
];
/// Quality levels of shaded corners, from 0.
pub const SHADE_QUALITIES: [&str; 4] = [
    "Quality: low",
    "Quality: medium",
    "Quality: high",
    "Quality: highest",
];

#[cfg(test)]
mod tests {
    use super::*;
    use pentimento_ipc::LightSettings;

    #[test]
    fn only_shining_area_lights_with_shadows_count_towards_their_limit() {
        let light = |kind, enabled, shadows| {
            let mut light = LightSettings::new(kind);
            (light.enabled, light.shadows) = (enabled, shadows);
            let name = String::new();
            SceneLightInfo {
                id: 0,
                name,
                selected: false,
                light,
                picture: None,
            }
        };
        let mut lights = vec![light(LightKind::Area, true, true); MOST_SHADOWED];
        lights.push(light(LightKind::Area, false, true));
        lights.push(light(LightKind::Area, true, false));
        lights.push(light(LightKind::Spot, true, true));
        assert_eq!(too_many_shadows(&lights), None);
        lights.push(light(LightKind::Area, true, true));
        let told = too_many_shadows(&lights).unwrap();
        assert!(told.starts_with("17 area lights have shadows switched on, but only 16 can"));
    }

    #[test]
    fn a_normal_lens_sees_about_27_degrees_and_both_ways_agree() {
        assert!((field_of_view(50.0) - 26.99).abs() < 0.01);
        for lens in [8.0, 35.0, 270.0] {
            assert!((focal_length(field_of_view(lens)) - lens).abs() < 0.01);
        }
    }

    #[test]
    fn hours_are_shown_as_on_a_clock() {
        assert_eq!(clock(0.0), "00:00");
        assert_eq!(clock(13.25), "13:15");
        assert_eq!(clock(9.999), "10:00");
        assert_eq!(clock(24.0), "00:00");
    }
}
