//! Request correlation and progress. All state changes go through Session::execute.
use super::*;

#[derive(schemars::JsonSchema, Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressUnit {
    Edits,
    Scanlines,
    Stages,
    RayTests,
}

/// Counts work completed before publication. Only a final response confirms success.
#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct Progress<'a> {
    #[schemars(extend("const" = API_VERSION))]
    pub version: u32,
    pub request_id: &'a str,
    #[schemars(extend("const" = "progress"))]
    pub event: &'static str,
    pub unit: ProgressUnit,
    pub completed: usize,
    pub total: usize,
}

/// A stream control message interrupts the matching active request.
#[derive(Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cancellation {
    #[schemars(extend("const" = API_VERSION))]
    pub version: u32,
    pub cancel: String,
}

#[derive(Deserialize)]
struct Header {
    request_id: String,
    version: Option<u32>,
}

impl Session {
    /// One complete response, even when the request cannot be decoded.
    pub fn request_json(&mut self, line: &str) -> Response {
        self.request_json_with_progress(line, |_| true)
    }

    /// Return false from the callback to cancel at a progress boundary.
    pub fn request_json_with_progress(
        &mut self,
        line: &str,
        progress: impl FnMut(Progress<'_>) -> bool,
    ) -> Response {
        match serde_json::from_str(line) {
            Ok(request) => self.request_with_progress(request, progress),
            Err(error) => {
                // Preserve the ID for unknown operations and invalid parameters.
                // Skip the command body without building a second JSON tree.
                let header = serde_json::from_str::<Header>(line).ok();
                let unsupported = header
                    .as_ref()
                    .and_then(|h| h.version)
                    .is_some_and(|v| v != API_VERSION);
                let id = header.map(|h| h.request_id).unwrap_or_default();
                let failure = if unsupported {
                    Failure::new(Code::UnsupportedVersion, "Use API version 1")
                } else {
                    Failure::new(Code::InvalidRequest, error.to_string())
                };
                self.response(id, Err(failure))
            }
        }
    }

    pub fn request(&mut self, request: Request) -> Response {
        self.request_with_progress(request, |_| true)
    }

    pub fn request_with_progress(
        &mut self,
        request: Request,
        mut progress: impl FnMut(Progress<'_>) -> bool,
    ) -> Response {
        let Request {
            version,
            request_id,
            expected_revision,
            command,
        } = request;
        if version != API_VERSION {
            return self.response(
                request_id,
                Err(Failure::new(Code::UnsupportedVersion, "Use API version 1")),
            );
        }
        let unit = match &command {
            Command::Edit { .. } => Some(ProgressUnit::Edits),
            Command::Raycast { .. } => Some(ProgressUnit::RayTests),
            Command::RenderViewport { .. } => Some(ProgressUnit::Stages),
            Command::Render { .. }
            | Command::RenderProject { .. }
            | Command::RenderAnimation { .. } => Some(ProgressUnit::Scanlines),
            _ => None,
        };
        let result =
            self.execute_report(expected_revision.as_deref(), command, |completed, total| {
                unit.is_none_or(|unit| {
                    progress(Progress {
                        version,
                        request_id: &request_id,
                        event: "progress",
                        unit,
                        completed,
                        total,
                    })
                })
            });
        self.response(request_id, result)
    }

    fn response(&self, request_id: String, result: Result<Execution, Failure>) -> Response {
        let (result, changes) = match result {
            Ok(report) => (Ok(report.outcome), report.changes),
            Err(error) => (Err(error), None),
        };
        Response {
            changes,
            version: API_VERSION,
            request_id,
            revision: self.revision(),
            unsaved: self.unsaved(),
            can_undo: !self.undo.is_empty(),
            can_redo: !self.redo.is_empty(),
            result,
        }
    }
}

/// Report the last fully completed edit while a single operation runs.
/// The calling thread owns progress and I/O. The worker borrows only the
/// candidate document, so it must stop before the transaction can return.
pub(super) fn apply_edit(
    document: &mut ProjectDocument,
    edit: Edit,
    next_light: &mut u32,
    mut keep_going: impl FnMut() -> bool,
) -> Result<(), Failure> {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;
    let signal = Arc::new(AtomicBool::new(false));
    let long = matches!(
        edit,
        Edit::Import { .. }
            | Edit::ImportAtSource { .. }
            | Edit::EditableCopy { .. }
            | Edit::Texture { .. }
            | Edit::Model { .. }
            | Edit::SculptTools { .. }
            | Edit::Layers { .. }
            | Edit::ResizePaint { .. }
            | Edit::PreparePaint { .. }
            | Edit::BakeHeight { .. }
            | Edit::Canvas { .. }
            | Edit::PaintCanvas { .. }
            | Edit::ProjectCanvas { .. }
    );
    let reject = |e| Failure::new(Code::RejectedEdit, e);
    if !long {
        return document.edit(edit, next_light, &signal).map_err(reject);
    }
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel();
        let flag = signal.clone();
        let task = std::thread::Builder::new()
            .name("Pentimento edit".into())
            .spawn_scoped(scope, move || {
                let result = document.edit(edit, next_light, &flag);
                let _ = tx.send(());
                result
            })
            .map_err(|e| reject(format!("Cannot start an editing worker. {e}")))?;
        while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(75))
        {
            if !keep_going() {
                signal.store(true, Ordering::Relaxed);
                break;
            }
        }
        let result = task
            .join()
            .map_err(|_| reject("Editing worker stopped before returning a result".into()))?;
        if signal.load(Ordering::Relaxed) {
            return Err(Failure::new(
                Code::Cancelled,
                "Batch cancelled without applying changes",
            ));
        }
        result.map_err(reject)
    })
}
