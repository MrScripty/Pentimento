//! Keep JavaScript promises on the browser thread. Each file operation runs
//! against the editor at a frame boundary, after normal input handling.
use bevy::prelude::*;
use js_sys::{Function, Map, Promise, Uint8Array};
use pentimento_scene::{PictureRender, ProjectOwner, ProjectRevision};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;

struct Request {
    action: String,
    name: String,
    input: Vec<u8>,
    companions: Vec<(String, Vec<u8>)>,
    resolve: Function,
    reject: Function,
}

thread_local! {
    static RENDER: RefCell<Option<(Request, PictureRender)>> = const { RefCell::new(None) };
    static PENDING: RefCell<Option<Request>> = const { RefCell::new(None) };
}

/// Kept only until the browser confirms that IndexedDB committed the bytes.
/// Never associate the completion of a write with an intervening edit.
#[derive(Resource)]
struct Saving(ProjectRevision);

fn copy_file(data: &Uint8Array) -> Result<Vec<u8>, String> {
    let count = data.length() as usize;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(count).map_err(|_| {
        format!("Cannot fit {count} bytes into browser memory. Close other projects or use a desktop build.")
    })?;
    bytes.resize(count, 0);
    data.copy_to(&mut bytes);
    Ok(bytes)
}

fn related(files: Option<Map>) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut companions = Vec::new();
    if let Some(files) = files {
        for entry in files.entries() {
            let pair = js_sys::Array::from(&entry.map_err(|_| "Cannot read the selected files")?);
            let name = pair.get(0).as_string().ok_or("Missing file name")?;
            let data = pair
                .get(1)
                .dyn_into::<Uint8Array>()
                .map_err(|_| "Missing file data")?;
            companions.push((name, copy_file(&data)?));
        }
    }
    Ok(companions)
}

#[wasm_bindgen]
pub fn browser_file(
    action: String,
    name: String,
    input: Uint8Array,
    files: Option<Map>,
) -> Promise {
    let mut data = Some((action, name, input, files));
    Promise::new(&mut |resolve, reject| {
        let (action, name, input, files) = data.take().expect("promise executor called once");
        PENDING.with_borrow_mut(|pending| {
            // A close-warning poll may have arrived between two animation
            // frames. Let the requested operation take that frame. No answer
            // keeps the warning armed until the browser can check again.
            if action != "Changes"
                && let Some(poll) = pending.take_if(|job| job.action == "Changes")
            {
                let _ = poll.resolve.call1(&JsValue::NULL, &JsValue::UNDEFINED);
            }
            if pending.is_some() || RENDER.with_borrow(Option::is_some) {
                let _ = reject.call1(
                    &JsValue::NULL,
                    &"A file operation is already pending".into(),
                );
            } else {
                let copied = copy_file(&input).and_then(|main| Ok((main, related(files)?)));
                let (input, companions) = match copied {
                    Ok(data) => data,
                    Err(problem) => {
                        let _ = reject.call1(&JsValue::NULL, &problem.into());
                        return;
                    }
                };
                *pending = Some(Request {
                    action,
                    name,
                    input,
                    companions,
                    resolve,
                    reject,
                });
            }
        });
    })
}

#[wasm_bindgen]
pub fn render_progress() -> f64 {
    RENDER.with_borrow(|current| current.as_ref().map_or(0., |(_, job)| job.progress()))
}

#[wasm_bindgen]
pub fn cancel_render() {
    let active = RENDER
        .with_borrow_mut(Option::take)
        .map(|(request, _)| request);
    let request = active.or_else(|| {
        PENDING.with_borrow_mut(|pending| pending.take_if(|job| job.action == "Render"))
    });
    if let Some(request) = request {
        let _ = request
            .reject
            .call1(&JsValue::NULL, &"Rendering cancelled".into());
    }
}

fn step(request: Request, mut job: PictureRender) {
    let start = js_sys::Date::now();
    let result = loop {
        if let Some(result) = job.advance(2048) {
            break result;
        }
        if job.waiting_for_frame() || js_sys::Date::now() - start >= 8. {
            RENDER.with_borrow_mut(|active| *active = Some((request, job)));
            return;
        }
    };
    let _ = match result {
        Ok(bytes) => request
            .resolve
            .call1(&JsValue::NULL, &Uint8Array::from(&bytes[..])),
        Err(error) => request.reject.call1(&JsValue::NULL, &error.into()),
    };
}

/// A single download keeps every map together. PNG entries are already compressed.
fn image_download(world: &mut World) -> Result<JsValue, String> {
    let images = pentimento_scene::paint_images(world)?;
    let mut bytes = Vec::new();
    if let [image] = &images[..] {
        image.write_png(&mut bytes).map_err(|e| e.to_string())?;
    } else {
        let mut archive = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
        for image in images {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            archive
                .start_file(image.filename(), options)
                .map_err(|e| e.to_string())?;
            image.write_png(&mut archive).map_err(|e| e.to_string())?;
        }
        archive.finish().map_err(|e| e.to_string())?;
    }
    Ok(Uint8Array::from(&bytes[..]).into())
}

/// Remember the first scene, so that the page can close without a question until
/// something is changed in it.
pub(super) fn begin(world: &mut World, mut done: Local<bool>) {
    if !*done {
        *done = pentimento_scene::begin_project(world).is_some();
    }
}

pub(super) fn finish(world: &mut World) {
    if let Some((request, job)) = RENDER.with_borrow_mut(Option::take) {
        return step(request, job);
    }
    let Some(request) = PENDING.with_borrow_mut(Option::take) else {
        return;
    };
    use pentimento_scene::{
        ImportPlacement, glb_bytes, import_model_files_with_placement, open_project_bytes,
        project_bytes, project_has_unsaved_changes, project_snapshot,
    };
    let result = match request.action.as_str() {
        "Render" => {
            let shot = serde_json::from_slice::<pentimento_ipc::PictureRequest>(&request.input)
                .map_err(|e| e.to_string())
                .and_then(|output| PictureRender::start(world, output));
            match shot {
                Ok(job) => return step(request, job),
                Err(error) => Err(error),
            }
        }
        "Surroundings" => {
            pentimento_scene::use_panorama_bytes(world, &request.name, &request.input)
                .map(|()| JsValue::UNDEFINED)
        }
        action if action.starts_with("LightPicture/") => action["LightPicture/".len()..]
            .parse::<u32>()
            .map_err(|e| e.to_string())
            .and_then(|id| {
                pentimento_scene::use_slide_bytes(world, id, &request.name, &request.input)
            })
            .map(|()| JsValue::UNDEFINED),
        "Save" => project_snapshot(world).map(|(bytes, revision)| {
            world.insert_resource(Saving(revision));
            Uint8Array::from(&bytes[..]).into()
        }),
        "SaveComplete" => world
            .remove_resource::<Saving>()
            .ok_or_else(|| "There is no pending browser save.".to_owned())
            .and_then(|snapshot| {
                world
                    .resource_mut::<ProjectOwner>()
                    .acknowledge_save(snapshot.0)
            })
            .map(|()| JsValue::from_bool(project_has_unsaved_changes(world).unwrap_or(true))),
        "Changes" => project_has_unsaved_changes(world).map(JsValue::from_bool),
        "Autosave" => project_bytes(world).map(|bytes| Uint8Array::from(&bytes[..]).into()),
        "ExportImages" => image_download(world),
        "Export" => glb_bytes(world).map(|bytes| Uint8Array::from(&bytes[..]).into()),
        "Open" => open_project_bytes(world, request.input).map(|()| JsValue::UNDEFINED),
        "Recover" => open_project_bytes(world, request.input).map(|()| {
            world.resource_mut::<ProjectOwner>().mark_recovered();
            JsValue::UNDEFINED
        }),
        "Import" | "ImportAtSource" => {
            let placement = if request.action == "ImportAtSource" {
                ImportPlacement::Source
            } else {
                ImportPlacement::Arrange
            };
            import_model_files_with_placement(
                world,
                &request.name,
                &request.input,
                request.companions,
                placement,
            )
            .map(JsValue::from)
        }
        _ => Err("Unknown file operation".into()),
    };
    let _ = match result {
        Ok(value) => request.resolve.call1(&JsValue::NULL, &value),
        Err(message) => request.reject.call1(&JsValue::NULL, &message.into()),
    };
}
