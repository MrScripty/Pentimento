//! A render result in memory for embedded editors and browser downloads.
//! The caller owns the job. Dropping it releases its camera on the next
//! update even if the device hasn't returned the captured frame yet.
use super::{Kind, READY_FRAMES, SceneLook, busy, start};
use crate::OfflineRender;
use bevy::prelude::*;
use pentimento_ipc::{PictureRequest, RenderProfile, Renderer};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Weak, mpsc};

type Output = Result<Vec<u8>, String>;

pub(super) enum Destination {
    #[cfg(not(target_arch = "wasm32"))]
    File {
        step: crate::project::FileStep,
        output: Box<crate::export::Batch>,
    },
    Memory {
        frames: Weak<AtomicU32>,
        result: mpsc::Sender<Output>,
    },
}

impl Destination {
    pub fn cancelled(&self) -> bool {
        matches!(self, Self::Memory {frames, ..} if frames.strong_count() == 0)
    }

    pub fn progress(&self, ready: u32) {
        match self {
            Self::Memory { frames, .. } => {
                if let Some(frames) = frames.upgrade() {
                    frames.fetch_max(ready, Ordering::Relaxed);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::File { .. } => {}
        }
    }
}

enum Work {
    Trace(Box<OfflineRender>, Kind),
    Camera(Arc<AtomicU32>, mpsc::Receiver<Output>),
    Finished,
}

/// Render with the project's selected renderer. Output stays in memory.
/// Keep updating the Bevy app between calls to [Self::advance] when using
/// the viewport. The path tracer runs without a render device.
pub struct PictureRender(Work);

impl PictureRender {
    /// Use the extension of the requested name to choose PNG or EXR. No file
    /// is read or written. Size and transparency become an undoable edit.
    pub fn start(world: &mut World, request: PictureRequest) -> Result<Self, String> {
        let kind = Kind::of(Path::new(request.path.trim()))
            .ok_or("Choose a name ending in .png or .exr.")?;
        let profile = RenderProfile {
            width: request.width,
            height: request.height,
            transparent: request.transparent,
            ..world
                .get_resource::<SceneLook>()
                .ok_or("There are no render settings")?
                .render
        };
        profile.validate()?;
        if profile.renderer == Renderer::PathTracer {
            let render = OfflineRender::with_output(
                world,
                request.width,
                request.height,
                request.transparent,
            )?;
            return Ok(Self(Work::Trace(Box::new(render), kind)));
        }
        if busy(world) {
            return Err("The last picture is not finished yet.".into());
        }
        if !world.contains_resource::<bevy::render::renderer::RenderDevice>()
            || !world.contains_resource::<super::Prepared>()
        {
            return Err("Viewport rendering needs a graphics device and the camera plugin. Choose Path tracer to render without them.".into());
        }
        let (result, receiver) = mpsc::channel();
        let frames = Arc::new(AtomicU32::new(0));
        let target = Destination::Memory {
            frames: Arc::downgrade(&frames),
            result,
        };
        start(world, request, target, kind)?;
        super::super::set_render(world, profile)?;
        Ok(Self(Work::Camera(frames, receiver)))
    }

    /// Fraction of paths traced or camera frames ready for readback.
    pub fn progress(&self) -> f64 {
        match &self.0 {
            Work::Trace(job, _) => job.rows() as f64 / job.height() as f64,
            Work::Camera(frames, _) => {
                f64::from(frames.load(Ordering::Relaxed)) / f64::from(READY_FRAMES + 1)
            }
            Work::Finished => 1.,
        }
    }

    /// Trace up to `paths` more paths or collect a ready viewport frame.
    /// Returns `None` while work remains, then the bytes or a failure once.
    pub fn advance(&mut self, paths: usize) -> Option<Output> {
        let result = match &mut self.0 {
            Work::Trace(job, kind) => {
                if !job.advance(paths) {
                    return None;
                }
                match kind {
                    Kind::Png => job.png(),
                    Kind::Exr => job.exr(),
                }
            }
            Work::Camera(_, receiver) => match receiver.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err("The camera stopped before it returned the picture.".into())
                }
            },
            Work::Finished => return None,
        };
        self.0 = Work::Finished;
        Some(result)
    }

    /// True if a device frame is needed before the next poll can make progress.
    pub fn waiting_for_frame(&self) -> bool {
        matches!(self.0, Work::Camera(..))
    }
}
