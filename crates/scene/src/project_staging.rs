//! One unpublished file per destination, protected by the project's save lock.
//! Only the encoder's unfinished header can authorize cleanup after a crash.
use super::HEADER_BYTES;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

pub(super) fn unfinished() -> [u8; HEADER_BYTES] {
    let label = b"Pentimento unfinished project write v1\n";
    let mut header = [0; HEADER_BYTES];
    header[..label.len()].copy_from_slice(label);
    header
}

pub(super) fn path_for(project: &Path) -> PathBuf {
    // Fixed length, including for long or non-Unicode filenames.
    let key = blake3::hash(project.file_name().unwrap_or_default().as_encoded_bytes());
    project.with_file_name(format!(".pentimento-{}.tmp", key.to_hex()))
}

pub(super) struct Stage {
    pub path: PathBuf,
    #[cfg(not(target_arch = "wasm32"))]
    handle: same_file::Handle,
}

impl Stage {
    fn identify(path: PathBuf, file: &File) -> Result<Self, String> {
        #[cfg(not(target_arch = "wasm32"))]
        let handle = file
            .try_clone()
            .and_then(same_file::Handle::from_file)
            .map_err(|e| format!("Cannot identify the project temporary file. {e}"))?;
        #[cfg(target_arch = "wasm32")]
        let _ = file;
        Ok(Self {
            path,
            #[cfg(not(target_arch = "wasm32"))]
            handle,
        })
    }

    /// A sync tool might replace the staging path during a lengthy write.
    /// Neither cleanup nor publication should act on a replacement file.
    pub fn current(&self) -> bool {
        let regular = self.path.symlink_metadata().is_ok_and(|m| m.is_file());
        #[cfg(not(target_arch = "wasm32"))]
        let regular = regular
            && same_file::Handle::from_path(&self.path).is_ok_and(|other| self.handle == other);
        regular
    }

    pub fn create(project: &Path) -> Result<(Self, File), String> {
        let path = path_for(project);
        reclaim(project, &path)?;
        let file = File::create_new(&path)
            .map_err(|e| format!("Cannot create the project temporary file. {e}"))?;
        let stage = Self::identify(path, &file)?;
        Ok((stage, file))
    }

    pub fn remove(&self) -> Result<(), String> {
        if !self.current() {
            return Err("The project temporary file changed during the save.".into());
        }
        fs::remove_file(&self.path)
            .map_err(|e| format!("Cannot remove {}. {e}", self.path.display()))
    }
}

fn reclaim(project: &Path, path: &Path) -> Result<(), String> {
    let keep = || {
        format!(
            "Check the unpublished file at {} before retrying, or save to a different path.",
            path.display()
        )
    };
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Ok(m) if m.is_file() => (),
        _ => return Err(keep()),
    }
    let mut file = super::open_regular(path)?;
    let stage = Stage::identify(path.to_owned(), &file)?;
    // Where a rename cannot refuse to replace, publishing links and unlinks.
    // A crash between those two can leave a second name for
    // an already published project. Removing that name preserves the file.
    #[cfg(not(target_arch = "wasm32"))]
    if same_file::Handle::from_path(project).is_ok_and(|other| stage.handle == other) {
        return stage.remove();
    }
    #[cfg(target_arch = "wasm32")]
    let _ = project;
    let mut header = [0; HEADER_BYTES];
    if file.read_exact(&mut header).is_err() || header != unfinished() {
        return Err(keep());
    }
    stage.remove()
}
