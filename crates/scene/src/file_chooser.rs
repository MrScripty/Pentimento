//! Lets the user choose a file in the window of the desktop.
//!
//! The chooser belongs to the desktop, through its portal, and stays open as long as
//! the user likes. It therefore runs on a thread of its own. Where there is none, the
//! interface says so and the path is typed.

use crate::OutboundUiMessages;
use bevy::prelude::*;
use pentimento_ipc::{BevyToUi, FileChoice, FileUse};
use std::sync::Mutex;
use std::sync::mpsc::Receiver;

pub(crate) struct FileChooserPlugin;

impl Plugin for FileChooserPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FileChooser>().add_systems(
            First,
            answer.run_if(|chooser: Res<FileChooser>| chooser.0.is_some()),
        );
    }
}

/// The open chooser, if there is one.
#[derive(Resource, Default)]
struct FileChooser(Option<(FileUse, Mutex<Receiver<FileChoice>>)>);

/// Open the chooser. While one is open, the same request waits for its answer, and
/// any other one is answered as if the user had closed the window.
pub(crate) fn open(world: &mut World, purpose: FileUse, current: &str) {
    world.init_resource::<FileChooser>();
    if let Some((asked, _)) = &world.resource::<FileChooser>().0 {
        if *asked != purpose {
            let closed = FileChoice {
                available: true,
                ..unavailable(purpose)
            };
            tell(world, closed);
        }
        return;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let current = current.to_owned();
    let work = move || {
        // Without a receiver the editor is closing.
        let _ = sender.send(choose(purpose, &current));
    };
    let thread = std::thread::Builder::new().name("file chooser".into());
    match thread.spawn(work) {
        Ok(_) => {
            world.resource_mut::<FileChooser>().0 = Some((purpose, Mutex::new(receiver)));
        }
        Err(_) => tell(world, unavailable(purpose)),
    }
}

fn answer(world: &mut World) {
    use std::sync::mpsc::TryRecvError;
    let Some((purpose, receiver)) = world.resource_mut::<FileChooser>().0.take() else {
        return;
    };
    let received = receiver.lock().unwrap().try_recv();
    match received {
        Ok(choice) => tell(world, choice),
        Err(TryRecvError::Empty) => {
            world.resource_mut::<FileChooser>().0 = Some((purpose, receiver));
        }
        Err(TryRecvError::Disconnected) => tell(world, unavailable(purpose)),
    }
}

fn tell(world: &mut World, choice: FileChoice) {
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::FileChosen(choice));
    }
}

fn unavailable(purpose: FileUse) -> FileChoice {
    FileChoice {
        purpose,
        path: None,
        replace: false,
        available: false,
    }
}

/// Title, name of the kind of file and its extensions. The first one is added to
/// names without any.
#[cfg(any(test, not(target_arch = "wasm32")))]
fn description(purpose: FileUse) -> (&'static str, &'static str, &'static [&'static str]) {
    const PROJECT: &[&str] = &["pentimento", "json"];
    match purpose {
        FileUse::OpenProject => ("Open project", "Projects", PROJECT),
        FileUse::SaveProject => ("Save project", "Projects", PROJECT),
        FileUse::ImportModel => (
            "Import model",
            "Models",
            &["glb", "gltf", "obj", "stl", "ply"],
        ),
        FileUse::ImportModelAtSource => (
            "Import at file coordinates",
            "Models",
            &["glb", "gltf", "obj", "stl", "ply"],
        ),
        FileUse::ExportModel => ("Export model", "Models", &["glb", "obj"]),
        FileUse::OpenPanorama => ("Choose a panorama", "Panoramas", &["hdr", "exr"]),
        FileUse::OpenLightPicture => (
            "Choose a picture for the light",
            "Pictures",
            &["png", "jpg", "jpeg", "webp", "tga", "bmp"],
        ),
        FileUse::SavePicture => ("Save picture", "Pictures", &["png", "exr"]),
        FileUse::SaveLightMap => ("Save light map", "Light maps", &["exr"]),
    }
}

/// The answer for a path from the chooser, which asked before it returned the name of
/// an existing file.
#[cfg(any(test, not(target_arch = "wasm32")))]
fn chosen(purpose: FileUse, mut path: std::path::PathBuf) -> FileChoice {
    let mut replace = purpose.saves() && path.exists();
    let extensions = description(purpose).2;
    let known = path.extension().is_some_and(|own| {
        let own = own.to_string_lossy().to_lowercase();
        extensions.contains(&&own[..])
    });
    if purpose.saves() && !known {
        // The user has not agreed to replace a file of this longer name.
        replace = false;
        let mut name = path.into_os_string();
        name.push(".");
        name.push(extensions[0]);
        path = name.into();
    }
    FileChoice {
        purpose,
        path: Some(path.to_string_lossy().into_owned()),
        replace,
        available: true,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn choose(purpose: FileUse, current: &str) -> FileChoice {
    /// Nobody closes a window this quickly, so there was none.
    const TOO_QUICK: std::time::Duration = std::time::Duration::from_millis(250);
    let (title, kind, extensions) = description(purpose);
    let mut dialog = rfd::FileDialog::new()
        .set_title(title)
        .add_filter(kind, extensions);
    let current = std::path::Path::new(current.trim());
    let folder = current.parent().filter(|folder| folder.is_dir());
    if let Some(folder) = folder.filter(|_| current.is_absolute()) {
        dialog = dialog.set_directory(folder);
    }
    if purpose.saves() {
        let name = current.file_name().map(|name| name.to_string_lossy());
        let name = name.unwrap_or_else(|| format!("untitled.{}", extensions[0]).into());
        dialog = dialog.set_file_name(name);
    }
    let since = web_time::Instant::now();
    let path = match purpose.saves() {
        true => dialog.save_file(),
        false => dialog.pick_file(),
    };
    match path {
        Some(path) => chosen(purpose, path),
        None => FileChoice {
            available: since.elapsed() >= TOO_QUICK,
            ..unavailable(purpose)
        },
    }
}

#[cfg(target_arch = "wasm32")]
fn choose(purpose: FileUse, _: &str) -> FileChoice {
    unavailable(purpose)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_without_extension_gets_one_and_replaces_nothing_unasked() {
        let folder = std::env::temp_dir().join(format!("pentimento-choose-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["plain", "chair.GLB", "chair.png"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        let choice = |purpose, name: &str| {
            let choice = chosen(purpose, folder.join(name));
            let path = std::path::PathBuf::from(choice.path.unwrap());
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, choice.replace)
        };
        let export = FileUse::ExportModel;
        assert_eq!(choice(export, "plain"), ("plain.glb".into(), false));
        assert_eq!(choice(export, "chair.GLB"), ("chair.GLB".into(), true));
        assert_eq!(choice(export, "chair.png"), ("chair.png.glb".into(), false));
        assert_eq!(choice(export, "new.obj"), ("new.obj".into(), false));
        let import = FileUse::ImportModel;
        assert_eq!(choice(import, "plain"), ("plain".into(), false));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_closed_chooser_answers_once() {
        let mut app = App::new();
        app.init_resource::<OutboundUiMessages>()
            .add_plugins(FileChooserPlugin);
        let (sender, receiver) = std::sync::mpsc::channel();
        let purpose = FileUse::ImportModel;
        app.world_mut().resource_mut::<FileChooser>().0 = Some((purpose, Mutex::new(receiver)));
        // A second window is not opened, but nobody waits for it either.
        open(app.world_mut(), FileUse::OpenProject, "");
        open(app.world_mut(), purpose, "");
        app.update();
        let messages = |app: &App| app.world().resource::<OutboundUiMessages>().messages.len();
        assert_eq!(messages(&app), 1);
        sender.send(unavailable(purpose)).unwrap();
        app.update();
        app.update();
        assert_eq!(messages(&app), 2);
        let sent = &app.world().resource::<OutboundUiMessages>().messages[1];
        assert!(matches!(sent, BevyToUi::FileChosen(choice) if choice.purpose == purpose));
    }
}
