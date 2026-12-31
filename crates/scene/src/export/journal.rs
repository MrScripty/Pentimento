//! Durable multi-file publication. The lease covers encoding through cleanup.
//! A journal only fingerprints names the caller already supplied. Neither a
//! damaged journal nor a staged link can select another destination.
use super::{Output, identity};
use crate::project_file::{FileIdentity, open_regular, publish_new, sync_directory};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use web_time::{Duration, Instant};

const MAGIC: &[u8] = b"PENTIMENTO-EXPORT-1\n";
const RECORD: usize = 32 + 1 + 32 + 32;

pub(super) struct Journal {
    pub folder: PathBuf,
    lease: Option<File>,
    count: usize,
    keep: bool,
}

fn tag(path: &Path) -> blake3::Hash {
    blake3::hash(path.file_name().unwrap_or_default().as_encoded_bytes())
}

fn digest(path: &Path) -> Result<Option<[u8; 32]>, String> {
    Ok(identity(path)?.map(FileIdentity::digest))
}

fn missing(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

#[cfg(not(target_arch = "wasm32"))]
fn linked(left: &Path, right: &Path) -> bool {
    same_file::is_same_file(left, right).unwrap_or(false)
}
#[cfg(target_arch = "wasm32")]
fn linked(_: &Path, _: &Path) -> bool {
    false
}

/// Whether the file at a destination is the one that this export put there. The staged
/// file is gone after that, or it is a second name for the same file.
fn published(output: &Output, new: [u8; 32]) -> Result<bool, String> {
    let moved = missing(&output.staged) || linked(&output.path, &output.staged);
    Ok(moved && digest(&output.path)? == Some(new))
}

fn io(e: std::io::Error) -> String {
    format!("Export journal failed: {e}")
}

/// Take the lease. A program that this one is just starting holds its open files for a
/// moment, and with them the lease of an export that has ended.
fn lock(lease: &File) -> bool {
    const PATIENCE: Duration = Duration::from_millis(250);
    let begun = Instant::now();
    while lease.try_lock().is_err() {
        if cfg!(target_arch = "wasm32") || begun.elapsed() > PATIENCE {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

impl Journal {
    pub fn acquire(model: &Path, count: usize) -> Result<Self, String> {
        let folder = model.with_file_name(format!(".pentimento-export-{}", tag(model).to_hex()));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        let fresh = match builder.create(&folder) {
            Ok(()) => true,
            Err(e)
                if e.kind() == ErrorKind::AlreadyExists
                    && folder.symlink_metadata().is_ok_and(|m| m.is_dir()) =>
            {
                false
            }
            Err(e) => return Err(format!("Cannot stage this export: {e}")),
        };
        let path = folder.join("lease");
        let mut lease = if fresh {
            File::create_new(&path).map_err(io)?
        } else {
            if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err(format!(
                    "Another export may be starting. Check {} before retrying.",
                    folder.display()
                ));
            }
            File::options()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(io)?
        };
        if !lock(&lease) {
            return Err(format!("Another export to {} is running.", model.display()));
        }
        let mut journal = Self {
            folder,
            lease: None,
            count,
            keep: !fresh,
        };
        if fresh {
            lease.write_all(MAGIC).map_err(io)?;
            lease.sync_all().map_err(io)?;
        } else {
            let mut magic = vec![0; MAGIC.len()];
            lease.read_exact(&mut magic).map_err(io)?;
            if magic != MAGIC {
                return Err(format!(
                    "Unrecognized export folder at {}",
                    journal.folder.display()
                ));
            }
        }
        journal.lease = Some(lease);
        Ok(journal)
    }

    /// Record both versions before any user file moves. A partial index stays
    /// under a different name and has no power to undo a published file.
    pub fn prepare(&mut self, outputs: &[Output]) -> Result<(), String> {
        let temporary = self.folder.join("preparing");
        let mut file = File::create_new(&temporary).map_err(io)?;
        let mut hash = blake3::Hasher::new();
        for output in outputs {
            let mut record = [0; RECORD];
            record[..32].copy_from_slice(tag(&output.path).as_bytes());
            if let Some(old) = output.expected {
                record[32] = 1;
                record[33..65].copy_from_slice(&old.digest());
            }
            let new = digest(&output.staged)?.ok_or("The staged export disappeared")?;
            record[65..].copy_from_slice(&new);
            file.write_all(&record).map_err(io)?;
            hash.update(&record);
        }
        file.write_all(hash.finalize().as_bytes()).map_err(io)?;
        file.sync_all().map_err(io)?;
        drop(file);
        fs::rename(temporary, self.folder.join("pending")).map_err(io)?;
        sync_directory(&self.folder)?;
        sync_directory(self.folder.parent().ok_or("Missing export folder")?)?;
        self.keep = true;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<(), String> {
        sync_directory(self.folder.parent().ok_or("Missing export folder")?)?;
        fs::rename(self.folder.join("pending"), self.folder.join("complete")).map_err(io)?;
        sync_directory(&self.folder)?;
        self.keep = false;
        Ok(())
    }

    /// Recover before collecting conflicts, so the replacement decision covers
    /// every restored companion. This can also be retried after a second crash.
    pub fn recover(&mut self, outputs: &[Output]) -> Result<(), String> {
        if !self.keep {
            return Ok(());
        }
        let path = self.folder.join("pending");
        if !missing(&path) {
            let mut file = open_regular(&path)?;
            let bytes = outputs
                .len()
                .checked_mul(RECORD)
                .and_then(|n| n.checked_add(32))
                .ok_or("Export journal size overflow")?;
            if file.metadata().map_err(io)?.len() != bytes as u64 {
                return Err("The previous export has a different set of files. Retry with the original model and textures".into());
            }
            let mut hash = blake3::Hasher::new();
            let mut actions = Vec::with_capacity(outputs.len());
            for output in outputs {
                let mut record = [0; RECORD];
                file.read_exact(&mut record).map_err(io)?;
                hash.update(&record);
                if tag(&output.path).as_bytes() != &record[..32] || record[32] > 1 {
                    return Err("The export record does not match these destinations".into());
                }
                let old = (record[32] == 1).then(|| <[u8; 32]>::try_from(&record[33..65]).unwrap());
                let new = record[65..].try_into().unwrap();
                actions.push(Action::check(output, old, new)?);
            }
            let mut checksum = [0; 32];
            file.read_exact(&mut checksum).map_err(io)?;
            if hash.finalize().as_bytes() != &checksum {
                return Err("Damaged export record".into());
            }
            drop(file);
            for (output, action) in outputs.iter().zip(actions).rev() {
                action.undo(output)?;
            }
            self.finish()?;
        }
        self.clear()?;
        self.keep = false;
        Ok(())
    }

    fn clear(&self) -> Result<(), String> {
        let remove = |path: PathBuf| match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io(e)),
        };
        for name in ["preparing", "pending", "complete"] {
            remove(self.folder.join(name))?;
        }
        for i in 0..self.count {
            for extension in ["old", "new"] {
                remove(self.folder.join(format!("{i}.{extension}")))?;
            }
        }
        Ok(())
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        if self.keep || self.clear().is_err() {
            return;
        }
        self.lease.take();
        let _ = fs::remove_file(self.folder.join("lease"));
        let _ = fs::remove_dir(&self.folder);
    }
}

struct Action {
    remove: Option<[u8; 32]>,
    restore: Option<[u8; 32]>,
}

impl Action {
    fn check(output: &Output, old: Option<[u8; 32]>, new: [u8; 32]) -> Result<Self, String> {
        let path = &output.path;
        let backup = digest(&output.backup)?;
        let keep = Self {
            remove: None,
            restore: None,
        };
        if backup.is_some() && backup != old {
            return Err(format!("Unexpected backup for {}", path.display()));
        }
        if old.is_some() && backup.is_none() {
            return Ok(keep);
        }
        if missing(path) {
            return Ok(Self {
                remove: None,
                restore: backup,
            });
        }
        if backup.is_some() && linked(path, &output.backup) {
            return Ok(keep);
        }
        if published(output, new)? {
            return Ok(Self {
                remove: Some(new),
                restore: backup,
            });
        }
        if backup.is_none() && !missing(&output.staged) && !linked(path, &output.staged) {
            return Ok(keep);
        }
        Err(format!(
            "{} changed during export. Check the backup before replacing it.",
            path.display()
        ))
    }

    fn undo(self, output: &Output) -> Result<(), String> {
        if let Some(new) = self.remove {
            if !published(output, new)? {
                return Err(format!("{} changed during recovery", output.path.display()));
            }
            fs::remove_file(&output.path).map_err(io)?;
        }
        if let Some(old) = self.restore {
            if digest(&output.backup)? != Some(old) {
                return Err("An export backup changed during recovery".into());
            }
            publish_new(&output.backup, &output.path).map_err(io)?;
        }
        Ok(())
    }
}
