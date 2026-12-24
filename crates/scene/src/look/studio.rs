//! Built-in studios, drawn as panoramas of lamps in a dark room.

use super::environment::Environment;
use bevy::prelude::*;
use pentimento_ipc::SurroundingsKind;

/// A lamp with a soft edge, as seen from the middle of the room.
struct Lamp {
    /// Degrees to the right of the front, and above the horizon.
    toward: [f32; 2],
    /// Half its width and height at a distance of one.
    half: [f32; 2],
    light: Vec3,
}

impl Lamp {
    /// Light of this lamp from a direction in the room, whose front is +Z.
    fn seen(&self, direction: Vec3) -> Vec3 {
        const EDGE: f32 = 0.12;
        let [turn, lift] = self.toward.map(f32::to_radians);
        let center = Vec3::new(turn.sin() * lift.cos(), lift.sin(), turn.cos() * lift.cos());
        let depth = direction.dot(center);
        if depth <= 0.0 {
            return Vec3::ZERO;
        }
        let right = Vec3::new(turn.cos(), 0.0, -turn.sin());
        let up = center.cross(right);
        let place = direction / depth;
        let inside = |offset: f32, half: f32| {
            let t = ((half - offset.abs()) / (half * EDGE) + 0.5).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        self.light * inside(place.dot(right), self.half[0]) * inside(place.dot(up), self.half[1])
    }
}

/// The room of a studio, or none for surroundings that are no studio.
pub(super) fn studio(kind: SurroundingsKind) -> Option<Environment> {
    let warm = Vec3::new(1.0, 0.93, 0.84);
    let cool = Vec3::new(0.86, 0.93, 1.0);
    let (floor, ceiling, lamps) = match kind {
        SurroundingsKind::Sky | SurroundingsKind::Image => return None,
        SurroundingsKind::ThreePoint => {
            let key = Lamp {
                toward: [-45.0, 40.0],
                half: [0.45, 0.45],
                light: warm * 9.0,
            };
            let fill = Lamp {
                toward: [55.0, 15.0],
                half: [0.8, 0.6],
                light: cool * 0.9,
            };
            let back = Lamp {
                toward: [160.0, 45.0],
                half: [0.6, 0.25],
                light: Vec3::splat(8.0),
            };
            (0.06, 0.1, vec![key, fill, back])
        }
        SurroundingsKind::SoftBox => {
            let above = Lamp {
                toward: [0.0, 75.0],
                half: [1.1, 0.8],
                light: Vec3::splat(3.6),
            };
            (0.35, 0.18, vec![above])
        }
        SurroundingsKind::Rim => {
            let strip = |side: f32| Lamp {
                toward: [side * 135.0, 20.0],
                half: [0.18, 1.1],
                light: cool * 14.0,
            };
            (0.02, 0.035, vec![strip(-1.0), strip(1.0)])
        }
    };
    // The front faces the camera as a new project places it.
    let turn = Quat::from_rotation_y(-std::f32::consts::FRAC_PI_4);
    Some(Environment::draw(1024, |direction| {
        let direction = turn * direction;
        let room = floor + (ceiling - floor) * (direction.y * 0.5 + 0.5);
        let lamps: Vec3 = lamps.iter().map(|lamp| lamp.seen(direction)).sum();
        lamps + room
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studios_light_the_side_they_are_made_for() {
        // Light on a surface that faces this way, from samples all around it.
        let falls_on = |kind, normal: Vec3| {
            let room = studio(kind).unwrap();
            let cube = room.cube(0.3);
            let edge = cube.width() as usize;
            let texels = bytemuck::cast_slice::<u8, u32>(cube.data.as_ref().unwrap());
            let light = super::super::environment::irradiance(texels, edge, normal);
            light.element_sum() / 3.0
        };
        let front = Vec3::new(1.0, 0.0, 1.0).normalize();
        let three = SurroundingsKind::ThreePoint;
        assert!(falls_on(three, front) > 2.0 * falls_on(three, Vec3::NEG_Y));
        let soft = SurroundingsKind::SoftBox;
        assert!(falls_on(soft, Vec3::Y) > 2.0 * falls_on(soft, front));
        let rim = SurroundingsKind::Rim;
        assert!(falls_on(rim, -front) > 3.0 * falls_on(rim, front));
        // White surfaces in the main light come out neither dark nor burnt.
        for (kind, facing) in [(three, front), (soft, Vec3::Y), (rim, -front)] {
            let shown = falls_on(kind, facing) / std::f32::consts::PI;
            assert!((0.3..3.0).contains(&shown), "{kind:?}: {shown}");
        }
        assert!(studio(SurroundingsKind::Sky).is_none());
    }
}
