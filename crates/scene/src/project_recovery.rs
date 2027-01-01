//! A per-process checkpoint, published with the same checks as a normal save.
//! A held lease distinguishes interrupted sessions from other running editors.
use super::*;
use std::fs::{self, File};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const INTERVAL: Duration = Duration::from_secs(120);
const SNAPSHOT: &str = "changes.pentimento";

pub(super) struct Session {
    path: PathBuf,
    lease: Option<Arc<File>>,
    written: Option<(ProjectRevision, FileIdentity)>,
    next: Instant,
}

fn root() -> Option<PathBuf> {
    let env = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let root = if cfg!(windows) {
        env("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|p| p.join("Library/Application Support"))
    } else {
        env("XDG_STATE_HOME").or_else(|| env("HOME").map(|p| p.join(".local/state")))
    };
    root.map(|p| p.join("pentimento/recovery"))
}

fn previous(root: &Path) -> Option<PathBuf> {
    fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_dir()
                || !entry.file_name().to_str()?.starts_with("session-")
            {
                return None;
            }
            let path = entry.path().join(SNAPSHOT);
            let meta = path.symlink_metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            let lease = File::options()
                .read(true)
                .write(true)
                .open(entry.path().join("lease"))
                .ok()?;
            lease.try_lock().ok()?;
            Some((meta.modified().ok()?, path))
        })
        .max()
        .map(|(_, path)| path)
}

impl Session {
    pub(super) fn start() -> Result<(Self, Option<PathBuf>), String> {
        let root = root().ok_or("Autosave unavailable. No application state directory.")?;
        let previous = previous(&root);
        Ok((Self::create(&root)?, previous))
    }

    fn create(root: &Path) -> Result<Self, String> {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let folder = root.join(format!("session-{now}-{}", std::process::id()));
        let failed = |e| {
            format!(
                "Cannot set up automatic recovery in {}: {e}",
                root.display()
            )
        };
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(root).map_err(failed)?;
        builder.recursive(false).create(&folder).map_err(failed)?;
        let lease = File::create_new(folder.join("lease")).map_err(failed)?;
        lease.lock().map_err(failed)?;
        Ok(Self {
            path: folder.join(SNAPSHOT),
            lease: Some(Arc::new(lease)),
            written: None,
            next: Instant::now() + INTERVAL,
        })
    }

    pub(super) fn due(&self) -> bool {
        Instant::now() >= self.next
    }

    pub(super) fn discard(&mut self) {
        let Some((_, expected)) = self.written else {
            return;
        };
        let current = project_file::open_regular(&self.path)
            .and_then(|mut f| FileIdentity::of(&mut f).map_err(|e| e.to_string()));
        if current.as_ref() == Ok(&expected) && fs::remove_file(&self.path).is_ok() {
            self.written = None;
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Never remove a surviving snapshot during teardown. It may belong
        // to an interrupted session or to a write just finishing on exit.
        if self
            .lease
            .as_ref()
            .is_some_and(|f| Arc::strong_count(f) > 1)
            || self.written.is_some()
            || !matches!(self.path.try_exists(), Ok(false))
        {
            return;
        }
        let Some(folder) = self.path.parent() else {
            return;
        };
        self.lease.take();
        let _ = fs::remove_file(folder.join("lease"));
        let _ = fs::remove_file(folder.join(format!(".{SNAPSHOT}.lock")));
        let _ = fs::remove_dir(folder);
    }
}

pub(super) fn checkpoint(world: &mut World) {
    let mut desktop = world.resource_mut::<Desktop>();
    let Some(session) = &mut desktop.recovery else {
        return;
    };
    session.next = Instant::now() + Duration::from_secs(5);
    let path = session.path.clone();
    let lease = session.lease.clone();
    let last = session.written;
    if idle(world).is_err() || save_ready(world).is_err() {
        return;
    }
    // A large mesh that is being modeled is brought up to date in the background first.
    #[cfg(feature = "mesh_editing")]
    if crate::mesh_edit::delays_save(world) {
        return;
    }
    world
        .resource_mut::<Desktop>()
        .recovery
        .as_mut()
        .unwrap()
        .next = Instant::now() + INTERVAL;
    let document = match capture(world) {
        Ok((document, _)) => document,
        Err(message) => return report(world, AUTOSAVE, Err(message)),
    };
    let generation = project_generation(world);
    let saved = world.resource::<ProjectState>().saved_revision();
    // Comparing visits all geometry and paint of the project, and often finds nothing
    // new. Neither may hold up the window, so only the capture happens here.
    let work = move || {
        let _lease = lease;
        painting::threads::calmly();
        let revision = document.revision(generation)?;
        if saved == Some(revision) {
            return Ok(Checked::Saved);
        }
        if last.is_some_and(|(prior, _)| prior == revision) {
            return Ok(Checked::Same);
        }
        let expected = last.map(|(_, file)| file);
        let file = write_project(&document, &path, expected.as_ref())?;
        Ok(Checked::Written(revision, file))
    };
    let notice = world.resource::<ProjectState>().notice.clone();
    let started = run_in_background(world, AUTOSAVE, "", move || Finished::Checked(work()));
    world.resource_mut::<ProjectState>().notice = notice;
    if let Err(message) = started {
        report(world, AUTOSAVE, Err(message));
    }
}

/// Write a recovery copy below this folder now, as if it was due.
#[cfg(test)]
pub(crate) fn autosave_into(world: &mut World, folder: &Path) {
    world.init_resource::<Desktop>();
    if world.resource::<Desktop>().recovery.is_none() {
        let session = Session::create(folder).unwrap();
        world.resource_mut::<Desktop>().recovery = Some(session);
    }
    checkpoint(world);
}

pub(crate) const AUTOSAVE: &str = "Autosave";

/// What an autosave found.
pub(crate) enum Checked {
    /// The project is as in its own file.
    Saved,
    /// The project is as in the last recovery copy.
    Same,
    Written(ProjectRevision, FileIdentity),
}

pub(crate) fn checked(world: &mut World, outcome: Checked) {
    let Some(session) = &mut world.resource_mut::<Desktop>().recovery else {
        return;
    };
    match outcome {
        Checked::Saved => session.discard(),
        Checked::Same => {}
        Checked::Written(revision, file) => {
            session.written = Some((revision, file));
            let place = session.path.display().to_string();
            world.resource_mut::<ProjectState>().notice = Some(format!(
                "Recovery copy written to {place}. Save to update your project."
            ));
        }
    }
}

pub(super) fn restore(world: &mut World, path: PathBuf) {
    let revision = match project_revision(world) {
        Ok(revision) => revision,
        Err(message) => return report(world, "Recover", Err(message)),
    };
    run_file_work(world, "Recover", "Reading the recovery copy.", move || {
        let lease = File::options()
            .read(true)
            .write(true)
            .open(path.with_file_name("lease"))
            .map_err(|e| format!("Cannot open recovery lease: {e}"))?;
        crate::project_file::lock_soon(&lease)
            .map_err(|_| "Another editor is recovering this project.")?;
        let (prepared, file) = read_project(&path)?;
        Ok(Box::new(move |world| {
            if project_revision(world)? != revision {
                return Err(
                    "The scene changed while reading the recovery copy. Your edits are intact."
                        .into(),
                );
            }
            install(world, prepared)?;
            // Adopt the interrupted session. Its checkpoint remains available
            // until a successful explicit save, discard, or newer checkpoint.
            let mut desktop = world.resource_mut::<Desktop>();
            desktop.recovery = Some(Session {
                path,
                lease: Some(Arc::new(lease)),
                written: Some((revision, file)),
                next: Instant::now() + INTERVAL,
            });
            let mut state = world.resource_mut::<ProjectState>();
            state.path = None;
            state.owned = None;
            state.mark_recovered();
            state.blocked = false;
            Ok("Recovered an interrupted session. Save As to keep this project.".into())
        }))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::tests::Folder;
    use crate::project::tests::{editor, save};

    fn session(app: &mut App, folder: &Folder) -> PathBuf {
        let session = Session::create(&folder.0).unwrap();
        let path = session.path.clone();
        app.insert_resource(Desktop {
            started: true,
            recovery: Some(session),
            ..default()
        });
        path
    }

    #[test]
    fn autosave_is_separate_from_the_owned_file_and_recovery_requires_save_as() {
        let folder = Folder::new();
        let original = folder.0.join("original.pentimento");
        let (mut app, target) = editor();
        let path = session(&mut app, &folder);
        assert!(save(&mut app, &original));
        let bytes = fs::read(&original).unwrap();
        checkpoint(app.world_mut());
        wait_for_project_operation(app.world_mut());
        assert!(!path.exists());
        for x in [13., 47.] {
            app.world_mut()
                .get_mut::<Transform>(target)
                .unwrap()
                .translation
                .x = x;
            app.world_mut().resource_mut::<OutboundUiMessages>().drain();
            checkpoint(app.world_mut());
            wait_for_project_operation(app.world_mut());
            assert!(path.exists());
            // The File menu tells of the copy. Nothing appears over the scene.
            let told = app.world_mut().resource_mut::<OutboundUiMessages>().drain();
            assert!(told.iter().any(|m| matches!(m,
                BevyToUi::ProjectStateChanged { notice: Some(text), .. }
                    if text.starts_with("Recovery copy written"))));
            assert!(
                !told
                    .iter()
                    .any(|m| matches!(m, BevyToUi::ProjectOperationFinished { .. }))
            );
            assert_eq!(previous(&folder.0), None);
            assert_eq!(fs::read(&original).unwrap(), bytes);
            assert!(project_has_unsaved_changes(app.world_mut()).unwrap());
            assert_eq!(
                app.world().resource::<ProjectState>().path.as_ref(),
                Some(&original)
            );
        }
        let expected = project_file_as_json(&path).unwrap();
        drop(app);
        assert_eq!(previous(&folder.0), Some(path.clone()));
        let (mut again, _) = editor();
        session(&mut again, &folder);
        restore(again.world_mut(), path.clone());
        wait_for_project_operation(again.world_mut());
        assert!(again.world().resource::<ProjectState>().path.is_none());
        assert!(project_has_unsaved_changes(again.world_mut()).unwrap());
        assert_eq!(previous(&folder.0), None);
        let recovered = folder.0.join("recovered.pentimento");
        assert!(save(&mut again, &recovered));
        assert_eq!(project_file_as_json(&recovered).unwrap(), expected);
        assert!(!path.exists());
        assert_eq!(fs::read(&original).unwrap(), bytes);
    }

    #[test]
    fn an_autosave_says_nothing_if_nothing_changed_and_lets_a_save_follow_it() {
        let folder = Folder::new();
        let (mut app, target) = editor();
        let path = session(&mut app, &folder);
        let own = folder.0.join("own.pentimento");
        assert!(save(&mut app, &own));
        let world = app.world_mut();
        let notice = world.resource::<ProjectState>().notice.clone();
        checkpoint(world);
        wait_for_project_operation(world);
        assert_eq!(world.resource::<ProjectState>().notice, notice);
        world.get_mut::<Transform>(target).unwrap().translation.x = 5.;
        checkpoint(world);
        assert!(world.resource::<ProjectState>().file_operation_pending());
        let command = ProjectCommand::Save {
            path: own.to_str().unwrap().to_owned(),
        };
        dispatch(world, &command);
        wait_for_project_operation(world);
        assert!(!project_has_unsaved_changes(world).unwrap());
        assert!(!path.exists(), "the saved file is newer than the copy");
        // The copy is there again after the next change, and stays as it is without one.
        world.get_mut::<Transform>(target).unwrap().translation.x = 6.;
        for _ in 0..2 {
            checkpoint(world);
            wait_for_project_operation(world);
        }
        assert!(path.exists());
    }

    #[test]
    fn cancelled_or_stale_close_never_destroys_the_window() {
        let (mut app, target) = editor();
        let world = app.world_mut();
        let window = world.spawn(PrimaryWindow).id();
        let before = project_revision(world).unwrap();
        answer(world, Action::Close(window), before, false);
        assert!(world.get_entity(window).is_ok());
        world.get_mut::<Transform>(target).unwrap().translation.y = 99.;
        answer(world, Action::Close(window), before, true);
        assert!(world.get_entity(window).is_ok());
        let after = project_revision(world).unwrap();
        answer(world, Action::Close(window), after, true);
        assert!(world.get_entity(window).is_err());
    }

    #[test]
    fn close_is_deferred_until_a_pending_save_finishes() {
        let folder = Folder::new();
        let (mut app, _) = editor();
        session(&mut app, &folder);
        let world = app.world_mut();
        let window = world.spawn(PrimaryWindow).id();
        world.resource_mut::<Desktop>().close = Some(window);
        let file = folder.0.join("save.pentimento");
        world.resource_mut::<ProjectState>().waiting = Some(WaitingSave {
            path: file.to_str().unwrap().to_owned(),
            replace: false,
            since: Instant::now(),
        });
        advance(world);
        assert!(world.get_entity(window).is_ok());
        wait_for_project_operation(world);
        advance(world);
        assert!(world.get_entity(window).is_err());
        assert!(read_project(&file).is_ok());
    }
}
