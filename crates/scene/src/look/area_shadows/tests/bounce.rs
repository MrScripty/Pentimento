//! Exercise the editor's real lighting, including transitions and the ground
//! extending beyond the compact part of the scene.
use super::editor::look;
use super::*;
use crate::look::{SceneLook, bounce};
use pentimento_ipc::{BounceSettings, BounceStatus, LookCommand, SceneObjectCommand};

fn status(world: &World) -> BounceStatus {
    bounce::status(world, world.resource::<SceneLook>().bounce)
}

fn settled(studio: &mut Studio) {
    studio.wait(|world| {
        assert_ne!(status(world), BounceStatus::Failed);
        status(world) == BounceStatus::Ready
    });
    studio.rest();
    assert_eq!(status(studio.app.world()), BounceStatus::Ready);
}

#[test]
#[ignore = "requires a graphics device"]
fn bounced_light_reaches_shadow_and_the_sky_survives_outside_the_grid() {
    let size = UVec2::new(256, 160);
    let mut studio = Studio::editor(&still_life(), size);
    studio
        .app
        .world_mut()
        .entity_mut(studio.parts[0])
        .insert(crate::Ground);
    let mut view = studio.app.world().resource::<SceneLook>().view.clone();
    view.exposure = 14.;
    look(&mut studio.app, LookCommand::SetView(view));
    let surroundings = studio
        .app
        .world()
        .resource::<SceneLook>()
        .surroundings
        .clone();
    let lit = pentimento_ipc::Surroundings {
        brightness: 0.025,
        ..surroundings
    };
    look(&mut studio.app, LookCommand::SetSurroundings(lit));
    studio.wait(|world| world.resource::<crate::look::surroundings::Cubes>().ready());
    studio.rest();
    let direct = studio.light();
    let settings = BounceSettings {
        enabled: true,
        resolution: 16,
        rays: 96,
        ..default()
    };
    look(&mut studio.app, LookCommand::SetBounce(settings));
    let mut lowest = f32::INFINITY;
    let started = std::time::Instant::now();
    let energy = |image: &[f32]| image.iter().sum::<f32>();
    while status(studio.app.world()) != BounceStatus::Ready {
        assert_ne!(status(studio.app.world()), BounceStatus::Failed);
        assert!(started.elapsed().as_secs() < 45);
        lowest = lowest.min(energy(&studio.next_light()) / energy(&direct));
    }
    studio.rest();
    let lit = studio.light();
    let diff: Vec<_> = lit
        .iter()
        .zip(&direct)
        .map(|(b, a)| (b - a).max(0.) * 4.)
        .collect();
    keep("bounced", size, &[&direct, &lit, &diff]);
    let brighter = diff.iter().filter(|d| **d > 0.01).count();
    let edge = size.x as usize * 6;
    let outside = |image: &[f32]| energy(&image[image.len() - edge..]);
    let retained = outside(&lit) / outside(&direct);
    println!(
        "First grid after {:?}, weakest frame {lowest}, {brighter} brighter pixels, energy {}/{}, edge {retained}",
        started.elapsed(),
        energy(&lit),
        energy(&direct)
    );
    assert!(lowest > 0.98);
    assert!(brighter > 500);
    assert!((0.99..1.01).contains(&retained));
    look(
        &mut studio.app,
        LookCommand::Object(SceneObjectCommand::Undo),
    );
    assert_eq!(status(studio.app.world()), BounceStatus::Off);
    studio.rest();
    assert_eq!(changes::differing(&direct, &studio.light()), 0);
    look(
        &mut studio.app,
        LookCommand::Object(SceneObjectCommand::Redo),
    );
    settled(&mut studio);
    assert_eq!(changes::differing(&lit, &studio.light()), 0);
    // A second edit supersedes an unfinished update. It must not install the
    // expensive intermediate volume, even if the first worker finishes late.
    look(
        &mut studio.app,
        LookCommand::SetBounce(BounceSettings {
            rays: 1_000_000,
            ..settings
        }),
    );
    let started = std::time::Instant::now();
    while started.elapsed().as_millis() < 210 {
        studio.frames(1);
    }
    assert_eq!(status(studio.app.world()), BounceStatus::Baking);
    assert_eq!(changes::differing(&lit, &studio.light()), 0);
    look(
        &mut studio.app,
        LookCommand::SetBounce(BounceSettings {
            strength: 0.,
            ..settings
        }),
    );
    settled(&mut studio);
    let without = studio.light();
    assert!(energy(&without) < energy(&lit));
    // Changing only the strength can reuse the previous sky and surface
    // samples. The result must match the first bake, including shadows.
    look(&mut studio.app, LookCommand::SetBounce(settings));
    settled(&mut studio);
    assert_eq!(changes::differing(&lit, &studio.light()), 0);
    studio
        .app
        .world_mut()
        .get_mut::<Transform>(studio.parts[1])
        .unwrap()
        .translation
        .x -= 0.2;
    studio.frames(1);
    assert_eq!(status(studio.app.world()), BounceStatus::Baking);
    settled(&mut studio);
}

#[test]
#[ignore = "requires a graphics device"]
fn an_enclosed_room_with_thin_walls_does_not_receive_light_from_outside() {
    let size = UVec2::new(256, 160);
    let mut studio = Studio::editor(&room_without_windows(), size);
    studio
        .app
        .world_mut()
        .entity_mut(studio.parts[0])
        .insert(crate::Ground);
    let mut view = studio.app.world().resource::<SceneLook>().view.clone();
    view.exposure = 14.;
    look(&mut studio.app, LookCommand::SetView(view));
    studio.rest();
    let direct = studio.light();
    let settings = BounceSettings {
        enabled: true,
        resolution: 16,
        rays: 96,
        ..default()
    };
    look(&mut studio.app, LookCommand::SetBounce(settings));
    settled(&mut studio);
    let lit = studio.light();
    let leak: Vec<_> = lit
        .iter()
        .zip(&direct)
        .map(|(b, a)| (b - a).max(0.))
        .collect();
    keep("bounce-room", size, &[&direct, &lit, &leak]);
    let most = leak.iter().copied().fold(0., f32::max);
    let count = leak.iter().filter(|v| **v > 0.001).count();
    println!("Bounced light leaked through the walls at {count} pixels, peak {most}");
    assert!(count < 4 && most < 0.01);
}
