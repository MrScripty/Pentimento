//! Prepare the complete set beside the destination. Publish the model last,
//! restoring earlier files if a later operation fails.
use crate::project_file::{FileIdentity, open_regular};
use bevy::prelude::Resource;
use std::fs::{self, File};
use std::io::{BufWriter, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[path = "journal.rs"]
mod journal;
use journal::Journal;

type Confirm = dyn Fn(&[PathBuf]) -> bool + Send + Sync;

/// Policy for replacing a set of existing export files.
/// The callback runs on the export worker, once, with every conflicting path.
/// Returning false cancels the whole export. Without a policy, only the
/// explicitly selected model file can be replaced.
#[derive(Resource, Clone)]
pub struct ExportConfirmation(Arc<Confirm>);

impl ExportConfirmation {
    pub fn new(decide: impl Fn(&[PathBuf]) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(decide))
    }
}

/// All pre-existing destinations for an export that needs more consent.
/// Keep paths separate from the explanation, including paths with newlines.
#[derive(Debug)]
pub(crate) struct PublicationError {
    pub(crate) message: String,
    pub(crate) conflicts: Vec<PathBuf>,
}

impl From<String> for PublicationError {
    fn from(message: String) -> Self {
        Self {
            message,
            conflicts: Vec::new(),
        }
    }
}

impl From<PublicationError> for String {
    fn from(error: PublicationError) -> Self {
        error.message
    }
}

struct Output {
    path: PathBuf,
    expected: Option<FileIdentity>,
    staged: PathBuf,
    backup: PathBuf,
}

pub(crate) struct Batch {
    journal: Journal,
    files: Vec<Output>,
}

fn identity(path: &Path) -> Result<Option<FileIdentity>, String> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() => {
            let mut file = open_regular(path)?;
            FileIdentity::of(&mut file)
                .map(Some)
                .map_err(|e| format!("Cannot read {}: {e}", path.display()))
        }
        Ok(_) => Err(format!(
            "Export refuses links and special files at {}.",
            path.display()
        )),
        Err(e) => Err(format!("Cannot inspect {}: {e}", path.display())),
    }
}

impl Batch {
    pub(crate) fn prepare(
        model: &Path,
        companions: impl IntoIterator<Item = PathBuf>,
        replace: bool,
        confirmation: Option<&ExportConfirmation>,
    ) -> Result<Self, PublicationError> {
        let paths = companions.into_iter().chain([model.to_owned()]);
        Self::plan(model, paths, |conflicts| {
            (!conflicts.iter().any(|p| p == model) || replace)
                && (!conflicts.iter().any(|p| p != model)
                    || confirmation.is_some_and(|c| (c.0)(conflicts)))
        })
    }

    /// A sequence has no main file. Even a conflict on just the first or
    /// last picture must go through the same explicit decision.
    #[cfg(feature = "atmosphere")]
    pub(crate) fn prepare_frames(
        prefix: &Path,
        paths: impl IntoIterator<Item = PathBuf>,
        confirmation: Option<&ExportConfirmation>,
    ) -> Result<Self, PublicationError> {
        Self::plan(prefix, paths, |conflicts| {
            confirmation.is_some_and(|c| (c.0)(conflicts))
        })
    }

    fn plan(
        model: &Path,
        paths: impl IntoIterator<Item = PathBuf>,
        consent: impl FnOnce(&[PathBuf]) -> bool,
    ) -> Result<Self, PublicationError> {
        let mut names = std::collections::HashSet::new();
        let mut items = Vec::new();
        for path in paths {
            if path.parent() != model.parent() || !names.insert(path.clone()) {
                return Err(format!(
                    "Invalid or duplicate export destination {}.",
                    path.display()
                )
                .into());
            }
            items.push(path);
        }
        let mut journal = Journal::acquire(model, items.len())?;
        let mut files: Vec<_> = items
            .into_iter()
            .enumerate()
            .map(|(i, path)| Output {
                path,
                expected: None,
                staged: journal.folder.join(format!("{i}.new")),
                backup: journal.folder.join(format!("{i}.old")),
            })
            .collect();
        journal.recover(&files).map_err(|e| {
            format!(
                "{e} Recovery files retained at {}",
                journal.folder.display()
            )
        })?;
        let mut conflicts = Vec::new();
        for output in &mut files {
            output.expected = identity(&output.path)?;
            if output.expected.is_some() {
                conflicts.push(output.path.clone());
            }
        }
        if !conflicts.is_empty() && !consent(&conflicts) {
            let message = conflicts
                .iter()
                .map(|p| super::taken(p))
                .collect::<Vec<_>>()
                .join("\n");
            return Err(PublicationError { message, conflicts });
        }

        Ok(Self { journal, files })
    }

    pub(crate) fn write(
        &self,
        index: usize,
        write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<()>,
    ) -> Result<(), String> {
        let output = &self.files[index];
        let failed = |e| format!("Cannot write {}: {e}", output.path.display());
        let file = File::create_new(&output.staged).map_err(failed)?;
        if output.expected.is_some() {
            let permissions = output.path.metadata().map_err(failed)?.permissions();
            file.set_permissions(permissions).map_err(failed)?;
        }
        let mut writer = BufWriter::with_capacity(1 << 20, file);
        write(&mut writer).map_err(failed)?;
        writer
            .into_inner()
            .map_err(|e| failed(e.into_error()))?
            .sync_all()
            .map_err(failed)
    }

    pub(crate) fn publish(mut self) -> Result<Vec<PathBuf>, String> {
        self.journal.prepare(&self.files)?;
        for output in &self.files {
            if let Err(problem) = output.publish() {
                if let Err(e) = self.journal.recover(&self.files) {
                    return Err(format!(
                        "{problem} Recovery files retained at {}. {e}",
                        self.journal.folder.display()
                    ));
                }
                return Err(problem);
            }
        }
        self.journal.finish().map_err(|e| {
            format!(
                "{e} Inspect {} before retrying.",
                self.journal.folder.display()
            )
        })?;
        Ok(self.files.into_iter().map(|file| file.path).collect())
    }
}

impl Output {
    fn publish(&self) -> Result<(), String> {
        let changed = || format!("{} changed during export. Try again.", self.path.display());
        let failed = |e| format!("Cannot publish {}: {e}", self.path.display());
        if identity(&self.path)? != self.expected {
            return Err(changed());
        }
        if self.expected.is_some() {
            fs::rename(&self.path, &self.backup).map_err(failed)?;
            crate::project_file::sync_directory(
                self.backup.parent().ok_or("Missing staging folder")?,
            )?;
            if identity(&self.backup)? != self.expected {
                return Err(changed());
            }
        }
        // Atomic create-if-absent. A newly appeared file is never overwritten.
        fs::hard_link(&self.staged, &self.path).map_err(failed)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::tests::Folder;
    use std::io::Write;

    #[test]
    fn failure_after_publishing_a_companion_restores_the_complete_previous_set() {
        let folder = Folder::new();
        let model = folder.file("art.obj", "old model");
        let image = folder.file("coat.png", "old paint");
        let new = folder.0.join("art.mtl");
        let policy = ExportConfirmation::new(|_| true);
        let batch =
            Batch::prepare(&model, [image.clone(), new.clone()], true, Some(&policy)).unwrap();
        for i in 0..3 {
            batch.write(i, |file| file.write_all(b"new")).unwrap();
        }
        // Simulate losing the last staged file after encoding succeeds.
        fs::remove_file(&batch.files[2].staged).unwrap();
        assert!(batch.publish().is_err());
        assert_eq!(fs::read(&image).unwrap(), b"old paint");
        assert_eq!(fs::read(&model).unwrap(), b"old model");
        assert!(!new.exists());
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 2);
    }

    #[test]
    fn newer_contents_and_new_destinations_are_never_covered_by_prior_approval() {
        let folder = Folder::new();
        let model = folder.file("art.obj", "first");
        let policy = ExportConfirmation::new(|_| true);
        for exists in [true, false] {
            let image = folder.0.join(if exists { "old.png" } else { "new.png" });
            if exists {
                fs::write(&image, "old").unwrap();
            }
            let batch = Batch::prepare(&model, [image.clone()], true, Some(&policy)).unwrap();
            batch.write(0, |file| file.write_all(b"paint")).unwrap();
            batch.write(1, |file| file.write_all(b"mesh")).unwrap();
            fs::write(&image, "external").unwrap();
            assert!(batch.publish().unwrap_err().contains("changed"));
            assert_eq!(fs::read(&image).unwrap(), b"external");
            assert_eq!(fs::read(&model).unwrap(), b"first");
        }
    }

    #[test]
    fn an_interrupted_export_is_restored_before_asking_about_replacement() {
        const CHILD: &str = "PENTIMENTO_TEST_INTERRUPTED_EXPORT";
        let names =
            |folder: &Path| ["paint.png", "new.png", "art.mtl"].map(|name| folder.join(name));
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            let policy = ExportConfirmation::new(|_| true);
            let mut batch =
                Batch::prepare(&root.join("art.obj"), names(&root), true, Some(&policy)).unwrap();
            for i in 0..4 {
                batch.write(i, |file| file.write_all(b"new")).unwrap();
            }
            batch.journal.prepare(&batch.files).unwrap();
            batch.files[0].publish().unwrap();
            batch.files[1].publish().unwrap();
            let library = &batch.files[2];
            // The worst point for a crash, between moving the old file
            // and creating the new name. No destructor runs.
            fs::rename(&library.path, &library.backup).unwrap();
            std::process::exit(91);
        }
        let folder = Folder::new();
        let model = folder.file("art.obj", "model");
        let image = folder.file("paint.png", "paint");
        let library = folder.file("art.mtl", "materials");
        let status=std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact").arg("export::publication::tests::an_interrupted_export_is_restored_before_asking_about_replacement")
            .env(CHILD,&folder.0).status().unwrap();
        assert_eq!(status.code(), Some(91));
        assert_eq!(fs::read(&image).unwrap(), b"new");
        assert!(!library.exists());
        assert!(folder.0.join("new.png").exists());
        let problem = Batch::prepare(&model, names(&folder.0), false, None)
            .err()
            .unwrap();
        for file in ["art.obj", "paint.png", "art.mtl"] {
            assert!(problem.message.contains(file), "{problem:?}");
        }
        assert_eq!(fs::read(&model).unwrap(), b"model");
        assert_eq!(fs::read(&image).unwrap(), b"paint");
        assert_eq!(fs::read(&library).unwrap(), b"materials");
        assert!(!folder.0.join("new.png").exists());
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 3);
    }

    #[test]
    fn a_live_writer_and_external_changes_are_protected_during_recovery() {
        let folder = Folder::new();
        let model = folder.file("art.obj", "old");
        let image = folder.file("image.png", "original");
        let policy = ExportConfirmation::new(|_| true);
        let start = || Batch::prepare(&model, [image.clone()], true, Some(&policy));
        let mut batch = start().unwrap();
        assert!(start().err().unwrap().message.contains("running"));
        for i in 0..2 {
            batch.write(i, |file| file.write_all(b"new")).unwrap();
        }
        batch.journal.prepare(&batch.files).unwrap();
        batch.files[0].publish().unwrap();
        let backup = batch.files[0].backup.clone();
        drop(batch);
        fs::write(&image, b"external").unwrap();
        assert!(
            start()
                .err()
                .unwrap()
                .message
                .contains("Recovery files retained")
        );
        assert_eq!(fs::read(&backup).unwrap(), b"original");
        assert_eq!(fs::read(&image).unwrap(), b"external");
        assert_eq!(fs::read(&model).unwrap(), b"old");
    }
}
