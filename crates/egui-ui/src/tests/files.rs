//! Work with files: projects, models, pictures and panoramas.
use super::*;
use egui::Key;

fn project(command: &UiToBevy) -> &ProjectCommand {
    match command {
        UiToBevy::ProjectCommand(command) => command,
        other => panic!("{other:?}"),
    }
}

#[test]
fn document_new_freezes_exact_generation_and_waits_for_matching_receipt() {
    let mut h = Harness::new();
    h.project();
    h.choose("File", "New Project");
    h.settle();
    h.snapshot.project.generation = "42".into();
    let commands = h.click("Discard and create new");
    assert!(
        matches!(project(&commands[0]), ProjectCommand::New { expected_generation, confirm_discard: true } if expected_generation == "18446744073709551615")
    );
    assert!(h.runtime.modal_open());
    assert!(h.click("Working…").is_empty());
    assert!(h.click("Cancel").is_empty());
    h.receipt("Save", true, "saved");
    h.settle();
    assert!(h.runtime.modal_open());
    h.receipt("New", false, "stale owner");
    h.settle();
    assert!(h.runtime.modal_open());
    assert!(h.shows("stale owner"));
    assert!(h.click("Cancel").is_empty());
    assert!(!h.runtime.modal_open());
}

#[test]
fn document_cancel_and_escape_send_no_destructive_command() {
    let mut h = Harness::new();
    h.project();
    h.choose("File", "New Project");
    assert!(h.click("Cancel").is_empty());
    assert!(!h.runtime.modal_open());
    h.choose("File", "New Project");
    h.settle();
    assert!(h.key(Key::Escape).is_empty());
    assert!(!h.runtime.modal_open());
}

#[test]
fn only_a_new_matching_receipt_closes_the_dialog() {
    let mut h = Harness::new();
    h.project();
    h.receipt("New", true, "old");
    h.choose("File", "New Project");
    h.click("Discard and create new");
    h.settle();
    assert!(h.runtime.modal_open(), "the old receipt is not the answer");
    h.receipt("New", true, "created");
    // An unrelated receipt in the same batch does not hide it.
    h.receipt("Save", true, "other");
    h.settle();
    assert!(!h.runtime.modal_open());
}

#[test]
fn an_open_dialog_keeps_the_whole_window_from_the_scene() {
    let mut h = Harness::new();
    h.project();
    h.choose("File", "New Project");
    h.settle();
    let whole = egui::Rect::from_min_size(egui::Pos2::ZERO, h.size);
    assert!(h.runtime.ui_regions().contains(&whole));
}

#[test]
fn save_uses_the_acknowledged_owned_path_and_save_as_remains_available() {
    let mut h = Harness::new();
    h.project();
    h.settle();
    h.key_with(Key::S, COMMAND);
    assert!(h.runtime.modal_open(), "there is no file yet");
    h.settle();
    h.key(Key::Escape);
    h.snapshot.project.path = Some("/tmp/owned.pentimento".into());
    for commands in [h.choose("File", "Save"), h.key_with(Key::S, COMMAND)] {
        let save = commands
            .iter()
            .filter(|c| matches!(c, UiToBevy::ProjectCommand(ProjectCommand::Save { path }) if path == "/tmp/owned.pentimento"));
        assert_eq!(save.count(), 1, "{commands:?}");
        assert!(!h.runtime.modal_open());
    }
    h.choose("File", "Save As...");
    h.settle();
    assert!(h.runtime.modal_open());
    let commands = h.enter("/tmp/other.pentimento");
    assert!(
        matches!(project(&commands[0]), ProjectCommand::Save { path } if path == "/tmp/other.pentimento")
    );
}

#[test]
fn a_file_is_chosen_in_a_window_of_the_desktop() {
    let mut h = Harness::new();
    h.project();
    h.choose("File", "Import model...");
    let commands = h.click("Browse…");
    assert!(matches!(
        &commands[..],
        [UiToBevy::ChooseFile { purpose: FileUse::ImportModel, current }] if current.is_empty()
    ));
    let chosen = |path: Option<&str>, available| {
        BevyToUi::FileChosen(FileChoice {
            purpose: FileUse::ImportModel,
            path: path.map(Into::into),
            replace: false,
            available,
        })
    };
    h.tell(chosen(Some("/tmp/chair.glb"), true));
    let commands = h.frame(vec![]);
    assert!(
        matches!(&commands[..], [UiToBevy::ModelCommand(ModelCommand::Import { path })] if path == "/tmp/chair.glb"),
        "{commands:?}"
    );
    h.receipt("Import", false, "The file is not a model.");
    h.settle();
    assert!(h.shows("The file is not a model."));
    h.click("Browse…");
    h.tell(chosen(None, false));
    h.settle();
    assert!(!h.has("Browse…"), "this desktop has no chooser");
    let commands = h.enter("/tmp/table.obj");
    assert!(
        matches!(&commands[..], [UiToBevy::ModelCommand(ModelCommand::Import { path })] if path == "/tmp/table.obj"),
        "{commands:?}"
    );
}

#[test]
fn an_export_says_what_and_whether_to_replace() {
    let mut h = Harness::new();
    h.project();
    h.choose("File", "Export model...");
    h.click("Only selected objects");
    h.click("Replace existing files");
    h.click("Absolute local file path");
    let commands = h.enter("/tmp/chair.glb");
    assert!(
        matches!(
            &commands[..],
            [UiToBevy::ModelCommand(ModelCommand::Export { path, selected_only: true, replace: true, own_geometry: false })]
                if path == "/tmp/chair.glb"
        ),
        "{commands:?}"
    );
}

#[test]
fn an_export_offers_two_shapes_only_if_objects_are_displaced() {
    let mut h = Harness::new();
    h.project();
    let commands = h.choose("File", "Export model...");
    let asked = |c: &UiToBevy| matches!(c, UiToBevy::ModelCommand(ModelCommand::GetDisplaced));
    assert_eq!(commands.iter().filter(|c| asked(c)).count(), 1);
    assert!(!h.has("As displayed"));
    h.tell(BevyToUi::DisplacedObjects {
        all: 1,
        selected: 0,
    });
    h.settle();
    assert!(h.shows(
        "Painted height becomes triangles. Details finer than those stay in the normal map."
    ));
    h.click("Only selected objects");
    h.settle();
    assert!(!h.has("As displayed"), "none of the selected ones");
    h.click("Only selected objects");
    h.settle();
    h.click("Own geometry");
    h.settle();
    assert!(h.shows(
        "Objects keep the triangles they have. All painted height stays in the normal map."
    ));
    h.click("Absolute local file path");
    let commands = h.enter("/tmp/chair.obj");
    assert!(
        matches!(
            &commands[..],
            [UiToBevy::ModelCommand(ModelCommand::Export {
                own_geometry: true,
                ..
            })]
        ),
        "{commands:?}"
    );
}

#[test]
fn a_picture_is_saved_in_the_size_that_was_chosen() {
    let mut h = Harness::new();
    h.project();
    h.tell(BevyToUi::LookStateChanged(Box::new(object::look())));
    h.choose("File", "Save picture...");
    h.settle();
    let sizes = pentimento_frontend_core::files::PICTURE_SIZES;
    let [width, height] = sizes[sizes.len() - 1];
    h.click(&format!("{width} × {height}"));
    h.click("Transparent background, without the ground");
    h.click("Absolute local file path");
    let commands = h.enter("/tmp/chair.png");
    let [UiToBevy::LookCommand(LookCommand::SavePicture(picture))] = &commands[..] else {
        panic!("{commands:?}");
    };
    assert_eq!([picture.width, picture.height], [width, height]);
    assert!(picture.transparent && !picture.replace);
}

#[test]
fn path_tracer_size_survives_the_picture_dialog_without_clamping() {
    let mut h = Harness::new();
    h.project();
    let mut look = object::look();
    look.render.renderer = Renderer::PathTracer;
    look.render.width = 9001;
    look.render.height = 1;
    h.tell(BevyToUi::LookStateChanged(Box::new(look)));
    h.choose("File", "Save picture...");
    h.settle();
    h.click("Absolute local file path");
    let commands = h.enter("/tmp/strip.png");
    let [UiToBevy::LookCommand(LookCommand::SavePicture(picture))] = &commands[..] else {
        panic!("{commands:?}");
    };
    assert_eq!((picture.width, picture.height), (9001, 1));
}
