//! Words and numbers of lights, surroundings and the camera.
use pentimento_ipc::{LightKind, SurroundingsKind, ToneMapping};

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
/// Surroundings that need no file.
pub const SURROUNDINGS: [(SurroundingsKind, &str); 4] = [
    (SurroundingsKind::Sky, "Sky and sun"),
    (SurroundingsKind::ThreePoint, "Studio: three lamps"),
    (SurroundingsKind::SoftBox, "Studio: soft box above"),
    (SurroundingsKind::Rim, "Studio: light from behind"),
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
