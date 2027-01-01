//! Views that the project keeps.
use super::commands::{LONGEST_NAME, record_settings, validate_view};
use super::history::Subject;
use super::{SceneLook, ViewSettings};
use crate::{MainCamera, OrbitCamera};
use bevy::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use pentimento_ipc::CameraMove;
use pentimento_ipc::SavedCamera;

/// More would not fit into a list.
const MOST: usize = 256;

pub(super) fn validate(cameras: &[SavedCamera]) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    let sound = |camera: &SavedCamera| {
        let numbers = camera.target.into_iter().chain([camera.yaw, camera.pitch]);
        numbers.into_iter().all(f32::is_finite)
            && camera.distance.is_finite()
            && camera.distance > 0.0
            && !camera.name.is_empty()
            && camera.name.len() <= LONGEST_NAME
            && validate_view(&lens(camera, ViewSettings::default())).is_ok()
    };
    let valid = cameras.len() <= MOST && cameras.iter().all(|c| sound(c) && ids.insert(c.id));
    valid
        .then_some(())
        .ok_or("The project's cameras are damaged.".into())
}

/// The view with the lens of a camera. Exposure and colors belong to the whole scene.
fn lens(camera: &SavedCamera, view: ViewSettings) -> ViewSettings {
    ViewSettings {
        field_of_view: camera.field_of_view,
        depth_of_field: camera.depth_of_field,
        focus: camera.focus,
        aperture: camera.aperture,
        ..view
    }
}

fn present(world: &mut World, id: u32, name: String) -> Result<SavedCamera, String> {
    let mut cameras = world.query_filtered::<&OrbitCamera, With<MainCamera>>();
    let orbit = cameras.iter(world).next().ok_or("There is no camera.")?;
    let view = &world.resource::<SceneLook>().view;
    Ok(SavedCamera {
        id,
        name,
        target: orbit.target.to_array(),
        yaw: orbit.yaw,
        pitch: orbit.pitch,
        distance: orbit.distance,
        field_of_view: view.field_of_view,
        depth_of_field: view.depth_of_field,
        focus: view.focus,
        aperture: view.aperture,
    })
}

fn change(world: &mut World, change: impl FnOnce(&mut Vec<SavedCamera>)) {
    record_settings(world, Subject::Once);
    change(&mut world.resource_mut::<SceneLook>().cameras);
}

fn find(world: &World, id: u32) -> Result<SavedCamera, String> {
    let mut cameras = world.resource::<SceneLook>().cameras.iter();
    let found = cameras.find(|c| c.id == id).cloned();
    found.ok_or("This camera is no longer there.".into())
}

pub(super) fn save(world: &mut World) -> Result<(), String> {
    let known = &world.resource::<SceneLook>().cameras;
    if known.len() >= MOST {
        return Err(format!("A project keeps up to {MOST} cameras."));
    }
    let id = known.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    let camera = present(world, id, format!("Camera {id}"))?;
    change(world, |cameras| cameras.push(camera));
    Ok(())
}

pub(super) fn update(world: &mut World, id: u32) -> Result<(), String> {
    let before = find(world, id)?;
    let next = present(world, id, before.name.clone())?;
    replace(world, before, next);
    Ok(())
}

pub(super) fn rename(world: &mut World, id: u32, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.len() > LONGEST_NAME {
        return Err("Enter a shorter name that is not empty.".into());
    }
    let before = find(world, id)?;
    let name = name.to_owned();
    let next = SavedCamera {
        name,
        ..before.clone()
    };
    replace(world, before, next);
    Ok(())
}

fn replace(world: &mut World, before: SavedCamera, next: SavedCamera) {
    if before != next {
        change(world, |cameras| {
            for camera in cameras.iter_mut().filter(|c| c.id == next.id) {
                camera.clone_from(&next);
            }
        });
    }
}

pub(super) fn remove(world: &mut World, id: u32) -> Result<(), String> {
    find(world, id)?;
    change(world, |cameras| cameras.retain(|c| c.id != id));
    Ok(())
}

/// Look through a saved camera. As when the user turns the view, only the lens can be
/// undone.
pub(super) fn look_through(world: &mut World, id: u32) -> Result<(), String> {
    let camera = find(world, id)?;
    show(world, &camera)
}

fn show(world: &mut World, camera: &SavedCamera) -> Result<(), String> {
    let mut cameras = world.query_filtered::<&mut OrbitCamera, With<MainCamera>>();
    let mut orbit = cameras
        .iter_mut(world)
        .next()
        .ok_or("There is no camera.")?;
    orbit.target = camera.target.into();
    (orbit.yaw, orbit.pitch, orbit.distance) = (camera.yaw, camera.pitch, camera.distance);
    let now = world.resource::<SceneLook>().view.clone();
    super::commands::set_view(world, lens(camera, now))
}

/// The way of the camera during a sequence, from where it is.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Way {
    start: SavedCamera,
    how: CameraMove,
    end: SavedCamera,
}

#[cfg(not(target_arch = "wasm32"))]
impl Way {
    pub fn of(world: &mut World, how: CameraMove) -> Result<Self, String> {
        let start = present(world, 0, "Start".into())?;
        let end = match how {
            CameraMove::Turn { degrees } if !degrees.is_finite() => {
                return Err("Choose how far the camera turns.".into());
            }
            CameraMove::Turn { .. } => start.clone(),
            CameraMove::To { camera } => find(world, camera)?,
        };
        Ok(Self { start, how, end })
    }

    /// Bring the camera to a share of its way. `frames` is how many share it.
    pub fn go(&self, world: &mut World, frame: f32, frames: u32) -> Result<(), String> {
        use std::f32::consts::{PI, TAU};
        let (start, end) = (&self.start, &self.end);
        let mut now = start.clone();
        match self.how {
            CameraMove::Turn { degrees } => {
                now.yaw += degrees.to_radians() * frame / frames as f32;
            }
            CameraMove::To { .. } => {
                let share = (frame / frames.saturating_sub(1).max(1) as f32).clamp(0.0, 1.0);
                let share = share * share * (3.0 - 2.0 * share);
                let of = |a: f32, b: f32| a + (b - a) * share;
                now.target = Vec3::from(start.target)
                    .lerp(end.target.into(), share)
                    .to_array();
                // The shorter way around.
                let turn = (end.yaw - start.yaw + PI).rem_euclid(TAU) - PI;
                now.yaw += turn * share;
                now.pitch = of(start.pitch, end.pitch);
                now.distance = start.distance * (end.distance / start.distance).powf(share);
                now.field_of_view = of(start.field_of_view, end.field_of_view);
                now.aperture = of(start.aperture, end.aperture);
                let sharp = |camera: &SavedCamera| camera.focus.unwrap_or(camera.distance);
                if start.focus.is_some() || end.focus.is_some() {
                    now.focus = Some(of(sharp(start), sharp(end)));
                }
            }
        }
        show(world, &now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> World {
        let mut world = World::new();
        world.init_resource::<SceneLook>();
        world.spawn((OrbitCamera::default(), MainCamera));
        world
    }

    fn orbit(world: &mut World) -> Mut<'_, OrbitCamera> {
        let mut cameras = world.query::<&mut OrbitCamera>();
        cameras.single_mut(world).unwrap()
    }

    #[test]
    fn a_saved_view_comes_back_with_its_lens() {
        let mut world = world();
        orbit(&mut world).yaw = 1.0;
        world.resource_mut::<SceneLook>().view.field_of_view = 20.0;
        save(&mut world).unwrap();
        save(&mut world).unwrap();
        validate(&world.resource::<SceneLook>().cameras).unwrap();
        orbit(&mut world).yaw = 2.0;
        world.resource_mut::<SceneLook>().view.field_of_view = 60.0;
        world.resource_mut::<SceneLook>().view.exposure = 3.0;
        look_through(&mut world, 1).unwrap();
        assert_eq!(orbit(&mut world).yaw, 1.0);
        let view = &world.resource::<SceneLook>().view;
        assert_eq!((view.field_of_view, view.exposure), (20.0, 3.0));
        rename(&mut world, 2, " Close ").unwrap();
        remove(&mut world, 1).unwrap();
        assert!(look_through(&mut world, 1).is_err());
        let left = &world.resource::<SceneLook>().cameras;
        assert_eq!((left.len(), &*left[0].name), (1, "Close"));
    }

    #[test]
    fn a_camera_goes_around_or_to_another() {
        let mut world = world();
        orbit(&mut world).yaw = 3.0;
        save(&mut world).unwrap();
        orbit(&mut world).yaw = -3.0;
        world.resource_mut::<SceneLook>().view.field_of_view = 60.0;
        let way = Way::of(&mut world, CameraMove::To { camera: 1 }).unwrap();
        for (frame, yaw, lens) in [
            (0., -3., 60.),
            (5., -std::f32::consts::PI, 52.5),
            (10., -3.2832, 45.),
        ] {
            way.go(&mut world, frame, 11).unwrap();
            let view = world.resource::<SceneLook>().view.field_of_view;
            let now = orbit(&mut world).yaw;
            assert!(
                (now - yaw).abs() < 1e-3 && (view - lens).abs() < 1e-3,
                "{now} {view}"
            );
        }
        let way = Way::of(&mut world, CameraMove::Turn { degrees: 360. }).unwrap();
        way.go(&mut world, 5., 10).unwrap();
        assert!((orbit(&mut world).yaw + 3.2832 - std::f32::consts::PI).abs() < 1e-3);
        assert!(Way::of(&mut world, CameraMove::To { camera: 7 }).is_err());
    }

    #[test]
    fn damaged_cameras_are_refused() {
        let mut world = world();
        save(&mut world).unwrap();
        let sound = world.resource::<SceneLook>().cameras.clone();
        let wrong: [fn(&mut Vec<SavedCamera>); 4] = [
            |c| c[0].distance = 0.0,
            |c| c[0].target[1] = f32::NAN,
            |c| c[0].field_of_view = 500.0,
            |c| c.push(c[0].clone()),
        ];
        for change in wrong {
            let mut cameras = sound.clone();
            change(&mut cameras);
            assert!(validate(&cameras).is_err());
        }
    }
}
