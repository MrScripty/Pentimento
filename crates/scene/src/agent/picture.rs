//! CPU and viewport stills have one destination policy. Check before
//! drawing, preserve the old bytes until publication, and return the paths
//! actually published by the batch.
use super::{Code, Failure, Outcome, ProjectDocument, RenderSettings};
use crate::export::{Batch, tracer::Snapshot};
use std::io::Write;
use std::path::{Path, PathBuf};

pub(super) fn save(
    path: PathBuf,
    replace: Vec<PathBuf>,
    draw: impl FnOnce(&Path, bool) -> Result<Vec<u8>, Failure>,
) -> Result<Outcome, Failure> {
    let exr =
        Snapshot::is_exr(&path).map_err(|message| Failure::new(Code::InvalidRequest, message))?;
    let batch =
        Batch::prepare(&path, [], replace.contains(&path), None).map_err(Failure::publication)?;
    let pixels = draw(&path, exr)?;
    batch
        .write(0, |file| file.write_all(&pixels))
        .map_err(Failure::file)?;
    let files = batch.publish().map_err(Failure::file)?;
    Ok(Outcome::Written { path, files })
}

pub(super) fn trace(
    scene: &ProjectDocument,
    path: PathBuf,
    replace: Vec<PathBuf>,
    settings: Option<RenderSettings>,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Outcome, Failure> {
    save(path, replace, |_, exr| {
        let mut world = scene.output_world().map_err(Failure::file)?;
        let shot = match settings {
            Some(settings) => Snapshot::preview(&mut world, settings),
            None => Snapshot::project(&mut world),
        }
        .map_err(|message| Failure::new(Code::InvalidRequest, message))?;
        let cancelled = || Failure::new(Code::Cancelled, "Rendering cancelled. No output written");
        if !progress(0, shot.height()) {
            return Err(cancelled());
        }
        shot.encode(exr, progress)
            .map_err(Failure::file)?
            .ok_or_else(cancelled)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{Command, Recovery, Session};
    use crate::import::tests::Folder;
    use std::fs;

    #[test]
    fn user_edits_after_render_admission_win_even_after_replace_approval() {
        let dir = Folder::new();
        let path = dir.file("picture.png", b"before");
        let mut session = Session::default();
        let output = || Command::Render {
            path: path.clone(),
            replace: vec![path.clone()],
            settings: RenderSettings {
                width: 12,
                height: 9,
                samples: 1,
                ..Default::default()
            },
        };
        let failure = session
            .execute(None, output(), |completed, _| {
                if completed == 0 {
                    fs::write(&path, b"editor").unwrap();
                }
                true
            })
            .unwrap_err();
        assert_eq!(failure.code, Code::FileError);
        assert_eq!(failure.recovery, Recovery::CheckFiles);
        assert_eq!(fs::read(&path).unwrap(), b"editor");

        let failure = session
            .execute(None, output(), |rows, total| rows < total)
            .unwrap_err();
        assert_eq!(failure.code, Code::Cancelled);
        assert_eq!(fs::read(&path).unwrap(), b"editor");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        assert_eq!(session.revision(), "0");
    }
}
