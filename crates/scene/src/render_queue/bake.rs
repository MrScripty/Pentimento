//! Light on the selected objects as textures.
use super::{Prepared, Work, folder, worker::Progress};
use crate::export::{Batch, ExportConfirmation, tracer::Snapshot};
use crate::selection::Selected;
use bevy::prelude::*;
use pentimento_ipc::{BakeCoordinates, BakeRequest, QueuedKind, RenderProfile};
use pentimento_renderer as render;
use std::io::Write;
use std::path::{Path, PathBuf};

/// An object that light is baked onto.
struct Receiver {
    id: u64,
    name: String,
}

pub(super) fn prepare(world: &mut World, request: &BakeRequest) -> Result<Prepared, String> {
    request.validate()?;
    let path = PathBuf::from(request.path.trim());
    if !Snapshot::is_exr(&path)? {
        return Err("Light maps are .exr files. Choose a name with this ending.".into());
    }
    folder(&path)?;
    let mut chosen = world.query_filtered::<Entity, (With<Selected>, With<Mesh3d>)>();
    let chosen: Vec<_> = chosen.iter(world).collect();
    if chosen.is_empty() {
        return Err("Select the objects that get a light map.".into());
    }
    let profile = RenderProfile {
        // A transparent picture has no ground, but light comes from it.
        transparent: false,
        ..world
            .get_resource::<crate::look::SceneLook>()
            .ok_or("There are no render settings")?
            .render
    };
    let mut scene = Snapshot::with_profile(world, profile)?;
    let receivers: Vec<_> = scene
        .receivers(&chosen)
        .into_iter()
        .map(|(entity, id)| Receiver {
            id,
            name: world
                .get::<Name>(entity)
                .map_or_else(|| "Object".into(), |name| name.to_string()),
        })
        .collect();
    if receivers.len() != chosen.len() {
        return Err("Show the selected objects first.".into());
    }
    let settings = render::BakeSettings {
        width: request.size,
        height: request.size,
        samples: request.samples,
        seed: profile.seed,
        bounces: profile.bounces.min(64),
        padding: request.padding,
        directional: request.directional,
        ao_distance: request.openness,
        ..Default::default()
    };
    let (coordinates, replace) = (request.coordinates, request.replace);
    // Maps hold the light of one moment.
    scene.still();
    let work: Work = Box::new(move |progress| {
        let mut renderer = scene.renderer()?;
        match coordinates {
            BakeCoordinates::Own => own(
                &mut renderer,
                &receivers,
                &settings,
                &path,
                replace,
                progress,
            ),
            BakeCoordinates::Shared => shared(
                &mut renderer,
                &receivers,
                &settings,
                &path,
                replace,
                progress,
            ),
        }
    });
    Ok((QueuedKind::LightMap, request.path.clone(), work))
}

/// The files of several objects have the names of these. The first is the path itself if
/// there is only one.
fn files(path: &Path, names: &[&str]) -> Vec<PathBuf> {
    if names.len() == 1 {
        return vec![path.to_owned()];
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut files = Vec::<PathBuf>::new();
    for name in names {
        let plain = |c: char| if c.is_alphanumeric() { c } else { '-' };
        let name: String = name.chars().take(80).map(plain).collect();
        let file = |suffix: &str| path.with_file_name(format!("{stem}-{name}{suffix}.exr"));
        let mut next = file("");
        let mut count = 2;
        while files.contains(&next) {
            next = file(&format!("-{count}"));
            count += 1;
        }
        files.push(next);
    }
    files
}

/// Publish all files at once, or none of them.
fn save(paths: &[PathBuf], contents: &[Vec<u8>], replace: bool) -> Result<(), String> {
    let (last, beside) = paths.split_last().ok_or("There is nothing to save")?;
    // The user agreed to replace all of them, or none.
    let agreed = replace.then(|| ExportConfirmation::new(|_| true));
    let batch = Batch::prepare(last, beside.iter().cloned(), replace, agreed.as_ref())?;
    // The batch numbers the files in this order, too.
    for (i, bytes) in contents.iter().enumerate() {
        batch.write(i, |file| file.write_all(bytes))?;
    }
    batch.publish()?;
    Ok(())
}

fn refusal(name: &str, message: &str) -> String {
    if message.contains("UVs overlap") {
        return format!(
            "The texture coordinates of {name} overlap. Bake with new ones, or unwrap it again."
        );
    }
    format!("{name}: {message}")
}

fn own(
    renderer: &mut render::Renderer,
    receivers: &[Receiver],
    settings: &render::BakeSettings,
    path: &Path,
    replace: bool,
    progress: Progress,
) -> Result<Option<String>, String> {
    let names: Vec<_> = receivers.iter().map(|r| &*r.name).collect();
    let paths = files(path, &names);
    // Asked before the work, and again when the files are published.
    if let Some(taken) = paths.iter().find(|path| !replace && path.exists()) {
        return Err(format!("{} exists already.", taken.display()));
    }
    let count = receivers.len();
    let mut maps = Vec::with_capacity(count);
    for (i, receiver) in receivers.iter().enumerate() {
        let settings = render::BakeSettings {
            object: receiver.id,
            ..settings.clone()
        };
        let mut told = |done, all| progress(i * all + done, count * all);
        let map = renderer
            .bake(&settings, &mut told)
            .map_err(|e| refusal(&receiver.name, &e))?;
        let Some(map) = map else { return Ok(None) };
        maps.push(map.exr()?);
    }
    save(&paths, &maps, replace)?;
    Ok(Some(match &paths[..] {
        [one] => format!("Saved {}", one.display()),
        [first, ..] => format!("Saved {count} light maps such as {}", first.display()),
        [] => String::new(),
    }))
}

fn shared(
    renderer: &mut render::Renderer,
    receivers: &[Receiver],
    settings: &render::BakeSettings,
    path: &Path,
    replace: bool,
    progress: Progress,
) -> Result<Option<String>, String> {
    let paths = [path.to_owned(), path.with_extension("json")];
    if let Some(taken) = paths.iter().find(|path| !replace && path.exists()) {
        return Err(format!("{} exists already.", taken.display()));
    }
    let layout = renderer.atlas(&render::AtlasSettings {
        objects: receivers.iter().map(|r| r.id).collect(),
        width: settings.width,
        height: settings.height,
        padding: settings.padding,
        ..Default::default()
    })?;
    let Some(map) = renderer.bake_atlas(&layout, settings, progress)? else {
        return Ok(None);
    };
    let names: std::collections::BTreeMap<_, _> =
        receivers.iter().map(|r| (r.id, &r.name)).collect();
    let coordinates = serde_json::json!({ "names": names, "layout": layout });
    let coordinates = serde_json::to_vec(&coordinates).map_err(|e| e.to_string())?;
    save(&paths, &[map.exr()?, coordinates], replace)?;
    Ok(Some(format!(
        "Saved {} and its coordinates",
        path.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_several_objects_are_told_apart() {
        let path = Path::new("/work/light.exr");
        assert_eq!(files(path, &["Box"]), [path]);
        let several = files(path, &["Box", "Old box/2", "Box"]);
        let expected = ["light-Box.exr", "light-Old-box-2.exr", "light-Box-2.exr"];
        assert_eq!(several, expected.map(|name| path.with_file_name(name)));
    }
}
