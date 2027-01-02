//! Numbered animation renders. A detached document samples every track and
//! moving light at one absolute time. Only staged files survive between frames.
use super::*;
use crate::animation::Cursor;
use crate::export::tracer::{Snapshot, live_camera};
use crate::export::{Batch, ExportConfirmation, PublicationError};
use crate::look::{SceneLook, cameras::Way};
use crate::render_page::Saving;
use pentimento_ipc::{CameraMove, FrameRange, RenderProfile};
use pentimento_renderer::{OutputFormat, Steady};
use std::io::Write;

/// So many frames before and after each one help to take out its noise.
const REACH: usize = 3;

impl ObjectDocument {
    pub(super) fn pose(&mut self, cursor: Option<Cursor>) -> Result<(), String> {
        let animation = self
            .animation
            .as_mut()
            .map(Arc::make_mut)
            .ok_or("Attach a rig before posing")?;
        animation.cursor = cursor;
        self.mesh
            .as_mut()
            .map(Arc::make_mut)
            .ok_or("Missing animated mesh")?
            .pose(animation)
    }
}

pub(super) struct Sequence {
    document: ProjectDocument,
    targets: Vec<(usize, String)>,
    path: PathBuf,
    range: FrameRange,
    profile: RenderProfile,
    total: usize,
    exr: bool,
    saving: Saving,
    camera: Option<CameraMove>,
}

impl Sequence {
    pub(super) fn new(
        document: ProjectDocument,
        targets: Vec<(usize, String)>,
        path: PathBuf,
        range: FrameRange,
        profile: Option<RenderProfile>,
    ) -> Result<Self, String> {
        range.validate()?;
        let exr = Snapshot::is_exr(&path)?;
        let profile = profile
            .or_else(|| document.look.as_ref().map(LookDocument::profile))
            .unwrap_or_default();
        profile.validate()?;
        let total = (range.frames as usize)
            .checked_mul(profile.height as usize)
            .ok_or("Too many scanlines for this device")?;
        let mut seen = HashSet::new();
        for (index, name) in &targets {
            let object = document
                .objects
                .get(*index)
                .ok_or("Missing animation target")?;
            if !seen.insert(*index) {
                return Err(format!("Choose only one clip for object {}", object.id));
            }
            if !object
                .animation
                .as_ref()
                .is_some_and(|a| a.rig.clips.iter().any(|c| c.name == *name))
            {
                return Err(format!("Object {} has no clip named {name:?}", object.id));
            }
        }
        Ok(Self {
            document,
            targets,
            path,
            range,
            profile,
            total,
            exr,
            saving: Saving::CPU,
            camera: None,
        })
    }

    fn paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        // Keep non-Unicode directory and file names intact for Rust callers.
        let stem = self.path.file_stem().expect("validated image path");
        let ext = self.path.extension().expect("validated image path");
        let width = (self.range.frames.ilog10() as usize + 1).max(6);
        (1..=self.range.frames).map(move |number| {
            let mut name = stem.to_owned();
            name.push(format!("-{number:0width$}."));
            name.push(ext);
            self.path.with_file_name(name)
        })
    }

    fn sample(&mut self, index: u32) -> Result<Snapshot, String> {
        let seconds = self.range.time_at(index);
        for (i, clip) in &self.targets {
            Arc::make_mut(&mut self.document.objects[*i]).pose(Some(Cursor {
                clip: clip.clone(),
                seconds,
            }))?;
        }
        let mut world = self.document.output_world()?;
        let mut end = None;
        if let Some(how) = self.camera {
            let way = Way::of(&mut world, how)?;
            let frames = self.range.frames;
            let shutter = world.resource::<SceneLook>().view.shutter;
            // Half of the blur is before the frame and half of it after.
            let half = 0.5 * shutter * self.range.fps as f32;
            if half > 0. {
                way.go(&mut world, index as f32 + half, frames)?;
                let (there, view) = live_camera(&mut world, self.profile)?;
                end = Some(pentimento_renderer::Stance {
                    eye: there.eye,
                    target: there.target,
                    vertical_fov: Some(there.vertical_fov),
                    focus: view.focus,
                });
            }
            way.go(&mut world, index as f32 - half, frames)?;
        }
        let mut shot = Snapshot::with_profile_at(&mut world, self.profile, seconds)?;
        shot.end = end;
        shot.saving = self.saving;
        Ok(shot)
    }

    pub(super) fn render(
        mut self,
        confirmation: Option<&ExportConfirmation>,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<Vec<PathBuf>>, PublicationError> {
        let total = self.total;
        if !progress(0, total) {
            return Ok(None);
        }
        // Budget the path table, identities, backups, journal and conflict report.
        // Pixel storage is checked by the tracer for one frame at a time.
        let per_path =
            1024u64.saturating_add((self.path.as_os_str().len() as u64).saturating_mul(6));
        painting::memory::room_for(u64::from(self.range.frames).saturating_mul(per_path))
            .map_err(|e| format!("Cannot prepare this many image destinations. {e}"))?;
        let batch = Batch::prepare_frames(&self.path, self.paths(), confirmation)?;
        let height = self.profile.height as usize;
        if self.profile.denoise && self.range.frames > 1 {
            return match self.steady(&batch, progress)? {
                true => batch.publish().map(Some).map_err(Into::into),
                false => Ok(None),
            };
        }
        for index in 0..self.range.frames {
            let base = (index as usize) * height;
            if !progress(base, total) {
                return Ok(None);
            }
            let snapshot = self.sample(index)?;
            let Some(bytes) = snapshot.encode(self.exr, |rows, _| progress(base + rows, total))?
            else {
                return Ok(None);
            };
            batch.write(index as usize, |file| file.write_all(&bytes))?;
        }
        if !progress(total, total) {
            return Ok(None);
        }
        batch.publish().map(Some).map_err(Into::into)
    }
}

impl Sequence {
    /// Take the noise out of all frames together, so that the rest of it doesn't flicker.
    fn steady(
        &mut self,
        batch: &Batch,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<bool, PublicationError> {
        let (total, height) = (self.total, self.profile.height as usize);
        let pixels = height as u64 * u64::from(self.profile.width);
        let kept = (2 * REACH + 1).min(self.range.frames as usize) * Steady::BYTES;
        painting::memory::room_for(pixels.saturating_mul(kept as u64))
            .map_err(|e| e.to_string())?;
        let format = match self.exr {
            true => OutputFormat::Exr,
            false => OutputFormat::Png,
        };
        let mut steady = Steady::new(REACH);
        let mut finished = 0;
        let seed = self.profile.seed;
        for index in 0..self.range.frames {
            let base = index as usize * height;
            if !progress(base, total) {
                return Ok(false);
            }
            // The same noise in all frames would not average out.
            self.profile.seed = seed.wrapping_add(index);
            let snapshot = self.sample(index)?;
            if !snapshot.add_to(&mut steady, |rows, _| progress(base + rows, total))? {
                return Ok(false);
            }
            while let Some(frame) = steady.next(index + 1 == self.range.frames)? {
                let bytes = frame.encode(format)?;
                batch.write(finished, |file| file.write_all(&bytes))?;
                finished += 1;
                if !progress(base + height, total) {
                    return Ok(false);
                }
            }
        }
        Ok(progress(total, total))
    }
}

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Only the active file worker owns a monitor. Progress is sampled by the
/// editor once per update, avoiding a queue of obsolete scanline reports.
pub(super) struct Monitor {
    height: usize,
    frames: u32,
    completed: AtomicUsize,
    changed: AtomicBool,
    cancelled: AtomicBool,
}

impl Monitor {
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.changed.store(true, Ordering::Release);
    }

    fn progress(&self, completed: usize, _: usize) -> bool {
        if self.completed.swap(completed, Ordering::Relaxed) != completed {
            self.changed.store(true, Ordering::Release);
        }
        !self.cancelled.load(Ordering::Relaxed)
    }

    pub(super) fn notice(&self) -> Option<String> {
        if !self.changed.swap(false, Ordering::Acquire) {
            return None;
        }
        if self.cancelled.load(Ordering::Relaxed) {
            return Some("Stopping after the current render step…".into());
        }
        let rows = self.completed.load(Ordering::Relaxed);
        let frame = rows / self.height + 1;
        if frame > self.frames as usize {
            return Some(format!("Finishing {} frames…", self.frames));
        }
        let percent = (rows % self.height) as u64 * 100 / self.height as u64;
        Some(format!(
            "Rendering frame {frame} of {} · {percent}%",
            self.frames
        ))
    }
}

fn desktop_targets(
    document: &ProjectDocument,
    request: &pentimento_ipc::SequenceRequest,
) -> Result<Vec<(usize, String)>, String> {
    let mut choices: std::collections::HashMap<_, _> = std::collections::HashMap::new();
    if !request.object.is_empty() {
        choices.insert(request.object.as_str(), &request.clip);
    }
    for item in &request.additional {
        if choices.insert(&item.id, &item.clip).is_some() {
            return Err(format!("Choose one clip for object {}", item.id));
        }
    }
    let mut targets = Vec::with_capacity(choices.len());
    for (index, obj) in document.objects.iter().enumerate() {
        if let Some(id) = obj.selectable.as_deref()
            && let Some(clip) = choices.remove(id)
        {
            if obj.hidden {
                return Err(format!("Show object {id} before rendering its clip"));
            }
            targets.push((index, clip.clone()));
        }
    }
    if let Some(id) = choices.keys().min() {
        return Err(format!("Object {id} is missing. Choose the clips again."));
    }
    Ok(targets)
}

fn prepare(
    world: &mut World,
    request: &pentimento_ipc::SequenceRequest,
) -> Result<Sequence, String> {
    if request.expected_generation != project_generation(world).to_string() {
        return Err("The project changed. Choose the clip again.".into());
    }
    if !request.object.is_empty() {
        crate::animation::timeline::target(world, &request.object)?;
    } else if request.camera.is_none() || !request.clip.is_empty() {
        return Err("Choose what moves.".into());
    }
    let (document, _) = capture(world)?;
    let targets = desktop_targets(&document, request)?;
    let mut job = Sequence::new(
        document,
        targets,
        PathBuf::from(&request.path),
        request.range,
        Some(request.profile),
    )?;
    job.saving = crate::render_page::saving(world);
    job.camera = request.camera;
    Ok(job)
}

fn saved(files: &[PathBuf]) -> String {
    format!(
        "Saved {} frames starting at {}",
        files.len(),
        files[0].display()
    )
}

/// The frames as work for the render queue.
pub(super) fn queued(
    world: &mut World,
    request: &pentimento_ipc::SequenceRequest,
) -> Result<crate::render_queue::Work, String> {
    let job = prepare(world, request)?;
    let confirmation = world.get_resource::<ExportConfirmation>().cloned();
    Ok(Box::new(move |progress| {
        let files = job.render(confirmation.as_ref(), progress)?;
        Ok(files.map(|files| saved(&files)))
    }))
}

pub(super) fn begin(
    world: &mut World,
    request: &pentimento_ipc::SequenceRequest,
) -> Result<(), String> {
    let job = prepare(world, request)?;
    crate::animation::timeline::pause(world);
    let confirmation = world.get_resource::<ExportConfirmation>().cloned();
    let monitor = Arc::new(Monitor {
        frames: job.range.frames,
        height: job.profile.height as usize,
        completed: AtomicUsize::new(0),
        changed: AtomicBool::new(true),
        cancelled: AtomicBool::new(false),
    });
    let worker = monitor.clone();
    let render = move || -> Result<Apply, String> {
        let files = job
            .render(confirmation.as_ref(), |done, total| {
                worker.progress(done, total)
            })?
            .ok_or("Rendering cancelled. No frames were published.")?;
        let message = saved(&files);
        Ok(Box::new(move |_| Ok(message)))
    };
    run_in_background(world, "Render", "Preparing animation…", move || {
        Finished::Other {
            operation: "Render",
            result: render(),
        }
    })?;
    let mut state = world.resource_mut::<ProjectState>();
    state
        .running
        .as_mut()
        .expect("started file worker")
        .sequence = Some(monitor);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::tests::Folder;
    use std::fs;

    fn sequence(folder: &Folder) -> Sequence {
        Sequence::new(
            new_document(&mut output::blank_world()),
            vec![],
            folder.0.join("a.b.png"),
            FrameRange {
                frames: 3,
                fps: 24.,
                start_seconds: 0.,
            },
            Some(RenderProfile {
                width: 8,
                height: 4,
                samples: 1,
                ..default()
            }),
        )
        .unwrap()
    }

    #[test]
    fn the_camera_goes_on_while_the_shutter_is_open() {
        let folder = Folder::new();
        let mut job = sequence(&folder);
        job.camera = Some(CameraMove::Turn { degrees: 90. });
        let eye = |shot: &Snapshot| Vec3::from(shot.job_view().0);
        let first = job.sample(0).unwrap();
        assert!(first.end.is_none(), "the shutter is as good as closed");
        let second = job.sample(1).unwrap();
        let (a, b) = (eye(&first), eye(&second));
        assert!((a.length() - b.length()).abs() < 1e-3);
        let turned = a.with_y(0.).angle_between(b.with_y(0.)).to_degrees();
        assert!((turned - 30.).abs() < 0.1, "{turned}");
        let mut world = job.document.output_world().unwrap();
        // Half a frame, a quarter before the picture and a quarter after it.
        world.resource_mut::<SceneLook>().view.shutter = 1. / 48.;
        job.document = capture(&mut world).unwrap().0;
        let shot = job.sample(1).unwrap();
        let end = Vec3::from(shot.end.unwrap().eye);
        let turned = eye(&shot).with_y(0.).angle_between(end.with_y(0.));
        assert!((turned.to_degrees() - 15.).abs() < 0.1, "{turned}");
    }

    #[test]
    fn a_change_after_approval_restores_earlier_files_and_keeps_the_newer_artwork() {
        let folder = Folder::new();
        let first = folder.file("a.b-000001.png", "first");
        let third = folder.file("a.b-000003.png", "third");
        let approved = vec![first.clone(), third.clone()];
        let policy = ExportConfirmation::new(move |paths| {
            assert_eq!(paths, approved);
            true
        });
        let mut changed = false;
        let result = sequence(&folder).render(Some(&policy), |done, total| {
            assert_eq!(total, 12);
            if !changed && done > 4 {
                assert_eq!(fs::read(&first).unwrap(), b"first");
                fs::write(&third, "newer").unwrap();
                changed = true;
            }
            true
        });
        assert!(
            result
                .unwrap_err()
                .message
                .contains("changed during export")
        );
        assert_eq!(fs::read(first).unwrap(), b"first");
        assert_eq!(fs::read(third).unwrap(), b"newer");
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 2);
    }

    #[test]
    fn cancelling_at_the_last_progress_boundary_removes_all_staging_files() {
        let folder = Folder::new();
        let mut complete = 0;
        let rendered = sequence(&folder)
            .render(None, |done, total| {
                if done == total {
                    complete += 1;
                }
                complete < 2
            })
            .unwrap();
        assert!(rendered.is_none());
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 0);
    }

    fn request() -> pentimento_ipc::SequenceRequest {
        pentimento_ipc::SequenceRequest {
            camera: None,
            expected_generation: (u64::MAX - 1).to_string(),
            object: "box".into(),
            clip: "Lift".into(),
            additional: Vec::new(),
            range: FrameRange {
                frames: 2,
                fps: 24.,
                start_seconds: 0.,
            },
            path: "box.png".into(),
            profile: RenderProfile::default(),
        }
    }

    #[test]
    fn desktop_actors_use_stable_ids_and_reject_hidden_missing_or_duplicate_choices() {
        let mut world = output::blank_world();
        world.init_resource::<PaintingResource>();
        let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        for (id, visibility) in [
            ("leaf", Visibility::Visible),
            ("behind", Visibility::Hidden),
            ("box", Visibility::Visible),
        ] {
            world.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
                crate::Selectable { id: id.into() },
                visibility,
            ));
        }
        let (doc, _) = capture(&mut world).unwrap();
        let mut request = request();
        request.additional.push(pentimento_ipc::ClipPlayback {
            id: "leaf".into(),
            clip: "Turn".into(),
        });
        assert_eq!(
            desktop_targets(&doc, &request).unwrap(),
            [(0, "Turn".into()), (2, "Lift".into())]
        );
        for (id, reason) in [("box", "one clip"), ("gone", "missing"), ("behind", "Show")] {
            request.additional[0].id = id.into();
            let error = desktop_targets(&doc, &request).unwrap_err();
            assert!(error.contains(reason) && error.contains(id), "{error}");
        }
    }

    #[test]
    fn a_delayed_render_command_cannot_target_a_replacement_document() {
        let mut world = output::blank_world();
        world.init_resource::<OutboundUiMessages>();
        world.resource_mut::<ProjectState>().generation = u64::MAX;
        let request = request();
        render_sequence(&mut world, &request);
        assert!(!world.resource::<ProjectState>().is_running());
        let messages = world.resource_mut::<OutboundUiMessages>().drain();
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, BevyToUi::ProjectOperationFinished {
            operation, success:false, message
        } if operation == "Render" && message.contains("project changed")))
        );
    }
}
