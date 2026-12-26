//! Live layers with a real renderer, from the command to the textures and the file.

use crate::live_latency::{Bench, changed};
use crate::live_show::EXCHANGED;
use crate::painted_height::{Displaced, PaintedHeight};
use crate::*;
use painting::procedural::{MaterialGraph, built_in_materials};
use painting::uv_layers::UvLayersDocument;
use pentimento_ipc::UvLayerCommand;
use pentimento_ipc::{BevyToUi, LiveLayerCommand, PaintCommand, ProjectCommand, UiToBevy};
use pentimento_ipc::{PaintedHeightSettings, PaintedHeightView};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn graph(key: &str) -> MaterialGraph {
    let all = built_in_materials();
    all.iter().find(|m| m.key == key).unwrap().graph()
}

fn studio(card: bool, key: &str) -> Bench {
    let mut bench = Bench::new(60, 512);
    let world = bench.app.world_mut();
    world.resource_mut::<crate::live_gpu::LiveCard>().off = !card;
    bench.create(key);
    bench
}

fn document(bench: &Bench) -> UvLayersDocument {
    let painting = bench.app.world().resource::<MeshPaintingResource>();
    painting.uv_layers(bench.id).unwrap().document().clone()
}

/// Bytes of every texture that shows paint.
fn textures(bench: &Bench) -> Vec<Vec<u8>> {
    let world = bench.app.world();
    let color = world.get::<MeshPaintTexture>(bench.object);
    let gloss = world.get::<crate::material_paint::PaintedMaterial>(bench.object);
    let relief = world.get::<crate::painted_relief::PaintedRelief>(bench.object);
    let images = world.resource::<Assets<Image>>();
    [
        color.map(|t| &t.image_handle),
        gloss.filter(|g| g.bound).map(|g| &g.image),
        relief.filter(|r| r.bound).map(|r| &r.image),
    ]
    .into_iter()
    .flatten()
    .map(|image| images.get(image).unwrap().data.clone().unwrap())
    .collect()
}

/// Run until a result of the card shows that the processor has not confirmed yet.
fn until_rough(bench: &mut Bench) {
    let started = Instant::now();
    while !crate::live_layers::unconfirmed(bench.app.world()) {
        bench.app.update();
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the card shows nothing"
        );
    }
}

fn greatest_step(a: &[Vec<u8>], b: &[Vec<u8>]) -> u8 {
    assert_eq!(a.len(), b.len());
    let all = a.iter().flatten().zip(b.iter().flatten());
    all.map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

#[test]
#[ignore = "needs a graphics card"]
fn the_card_shows_a_change_first_and_the_processor_has_the_last_word() {
    // Mossy rock also has gloss and relief.
    for key in ["wood", "mossy_rock"] {
        let other = changed(&graph(key), |_, _| true);
        let mut alone = studio(false, key);
        let before = document(&alone);
        alone.follow(&other);
        let expected = document(&alone);
        assert_ne!(before, expected);
        let drawn = textures(&alone);
        drop(alone);

        let mut both = studio(true, key);
        // The first look already is the processor's.
        assert_eq!(document(&both), before, "{key}");
        both.set(&other, 0);
        both.app.update();
        until_rough(&mut both);
        let quick = document(&both);
        assert_ne!(quick, before, "{key}: the change shows");
        both.wait();
        assert_eq!(document(&both), expected, "{key}: every number is the same");
        assert!(greatest_step(&textures(&both), &drawn) <= 1, "{key}");

        let command = UvLayerCommand::Undo;
        both.send(UiToBevy::PaintCommand(PaintCommand::UvLayers { command }));
        both.app.update();
        both.wait();
        assert_eq!(document(&both).layers, before.layers, "{key}: undone");
    }
}

/// Textures that were drawn by a worker and exchanged whole have to be the ones that
/// painting would draw texel by texel.
#[test]
#[ignore = "needs a graphics card"]
fn exchanged_textures_are_those_that_painting_would_draw() {
    let mut bench = studio(true, "mossy_rock");
    let own = graph("mossy_rock");
    let other = changed(&own, |_, _| true);
    let views = [
        (PaintedHeightView::Relief, 1.0),
        (PaintedHeightView::Relief, -2.5),
        (PaintedHeightView::Displaced, 0.5),
        (PaintedHeightView::Hidden, 1.0),
    ];
    for (turn, (view, amount)) in views.into_iter().enumerate() {
        let settings = PaintedHeightSettings {
            view,
            amount,
            ..default()
        };
        let world = bench.app.world_mut();
        world
            .entity_mut(bench.object)
            .insert(PaintedHeight(settings));
        bench.rest(10);
        // The moved surface is made on another thread, and relief changes with it.
        let started = Instant::now();
        while view == PaintedHeightView::Displaced && !stands(&bench) {
            bench.app.update();
            assert!(started.elapsed() < Duration::from_secs(30), "no geometry");
            std::thread::sleep(Duration::from_millis(2));
        }
        bench.rest(10);
        // One for the first look of the card, one for the word of the processor.
        let before = EXCHANGED.load(Ordering::Relaxed);
        let shape = displaced(&bench);
        bench.follow(if turn % 2 == 0 { &other } else { &own });
        let exchanged = textures(&bench);
        assert_eq!(EXCHANGED.load(Ordering::Relaxed), before + 2, "{view:?}");
        let hidden = view == PaintedHeightView::Hidden;
        assert_eq!(exchanged.len(), if hidden { 2 } else { 3 });
        let moved = displaced(&bench);
        assert_eq!(moved.is_some(), view == PaintedHeightView::Displaced);
        assert!(moved.is_none() || moved != shape, "geometry follows");

        let id = bench.id;
        let world = bench.app.world_mut();
        world
            .resource_mut::<MeshPaintingResource>()
            .sync_active_layer(id);
        for upload in [
            world.register_system_cached(crate::material_paint::upload_painted_material),
            world.register_system_cached(crate::painted_relief::upload_painted_relief),
            world.register_system_cached(crate::painted_height::show_displaced),
            world.register_system_cached(crate::mesh_painting_system::upload_mesh_dirty_tiles),
        ] {
            world.run_system(upload).unwrap();
        }
        assert_eq!(greatest_step(&textures(&bench), &exchanged), 0, "{view:?}");
        assert!(displaced(&bench) == moved, "{view:?}: the same geometry");
    }
}

/// Whether the geometry that painted height moves is there.
fn stands(bench: &Bench) -> bool {
    let displaced = bench.app.world().get::<Displaced>(bench.object);
    displaced.is_some_and(|d| d.is_shown() && !d.is_making())
}

/// Corners of the geometry that painted height moves.
fn displaced(bench: &Bench) -> Option<Vec<[Vec3; 3]>> {
    let displaced = bench.app.world().get::<Displaced>(bench.object)?;
    let surface = displaced.whole()?;
    let faces = 0..surface.face_count() as u32;
    Some(faces.map(|face| surface.face_positions(face)).collect())
}

/// The object as the graphics card draws it.
fn photo(bench: &mut Bench) -> Vec<u8> {
    use bevy::core_pipeline::tonemapping::Tonemapping;
    use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
    use std::sync::{Arc, Mutex};
    let taken: Arc<Mutex<Option<Image>>> = Arc::default();
    let place = taken.clone();
    let target = bench.target.clone();
    let world = bench.app.world_mut();
    // The usual one needs a table that this build goes without, and shows pink.
    let mut cameras = world.query_filtered::<Entity, With<MainCamera>>();
    let camera = cameras.single(world).unwrap();
    world.entity_mut(camera).insert(Tonemapping::None);
    bench.rest(10);
    let world = bench.app.world_mut();
    world
        .spawn(Screenshot::image(target))
        .observe(move |picture: On<ScreenshotCaptured>| {
            *place.lock().unwrap() = Some(picture.image.clone());
        });
    for _ in 0..300 {
        bench.app.update();
        if let Some(image) = taken.lock().unwrap().take() {
            return image.data.unwrap();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no picture arrives");
}

/// The other tests look at the textures in the processor's memory. What the user sees
/// is the graphics card's own copy, which an exchange has to reach as well.
#[test]
#[ignore = "needs a graphics card"]
fn exchanged_textures_reach_the_picture_on_the_screen() {
    let mut bench = studio(true, "mossy_rock");
    let before = photo(&mut bench);
    bench.follow(&changed(&graph("mossy_rock"), |_, _| true));
    let exchanged = photo(&mut bench);
    let id = bench.id;
    let world = bench.app.world_mut();
    world
        .resource_mut::<MeshPaintingResource>()
        .sync_active_layer(id);
    bench.rest(10);
    let drawn = photo(&mut bench);
    if let Ok(folder) = std::env::var("LIVE_PICTURES") {
        for (name, picture) in [
            ("before", &before),
            ("exchanged", &exchanged),
            ("drawn", &drawn),
        ] {
            std::fs::write(format!("{folder}/{name}.rgba"), picture).unwrap();
        }
    }
    let differ = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 1).count();
    println!(
        "bytes that differ: {} by the change, {} from drawing it again, of {}",
        differ(&before, &exchanged),
        differ(&exchanged, &drawn),
        before.len()
    );
    assert!(
        differ(&before, &exchanged) > before.len() / 100,
        "the change shows"
    );
    assert_eq!(differ(&exchanged, &drawn), 0);
}

#[test]
#[ignore = "needs a graphics card"]
fn a_file_holds_none_of_the_cards_numbers_and_a_baked_layer_waits_for_the_processors() {
    let other = changed(&graph("wood"), |_, _| true);
    let mut alone = studio(false, "wood");
    alone.follow(&other);
    let expected = document(&alone);
    drop(alone);

    let mut bench = studio(true, "wood");
    bench.set(&other, 0);
    bench.app.update();
    until_rough(&mut bench);
    let layer_id = bench.layer;
    let bake = LiveLayerCommand::Bake { layer_id };
    let world = bench.app.world();
    assert!(
        crate::live_layers::settled(world, bench.id, |_, _| true).is_err(),
        "{bake:?} has to wait"
    );

    let folder = std::env::temp_dir().join(format!("pentimento-card-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("card.pentimento.json");
    bench.send(UiToBevy::ProjectCommand(ProjectCommand::Save {
        path: path.to_string_lossy().into_owned(),
    }));
    let started = Instant::now();
    let saved = loop {
        bench.app.update();
        crate::project::finish_project_operation(bench.app.world_mut());
        let messages = &bench.app.world().resource::<OutboundUiMessages>().messages;
        let finished = messages.iter().rev().find_map(|m| match m {
            BevyToUi::ProjectOperationFinished {
                success, message, ..
            } => Some((*success, message.clone())),
            _ => None,
        });
        if let Some(finished) = finished {
            break finished;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "saving hangs");
        std::thread::sleep(Duration::from_millis(2));
    };
    let held = std::fs::File::open(&path).map(|mut f| crate::project_file::decode(&mut f));
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(saved.0, "{}", saved.1);
    let (_, held): (u32, Saved) = held.unwrap().unwrap().expect("a project file");
    let held: Vec<_> = held
        .objects
        .into_iter()
        .filter_map(|o| o.uv_layers)
        .collect();
    assert_eq!(held, [expected.recipes(|_| false)]);
}

/// The part of a project file that is looked at here.
#[derive(serde::Deserialize)]
struct Saved {
    objects: Vec<SavedObject>,
}
#[derive(serde::Deserialize)]
struct SavedObject {
    uv_layers: Option<UvLayersDocument>,
}
