//! Continue a file operation on the main thread across multiple frames.
//! A dropped step disconnects the receiver, just like an interrupted worker.
use super::{Apply, Finished, ProjectState, Running, file_worker, send_state};
use bevy::prelude::World;
use std::sync::{Mutex, mpsc};

pub(crate) struct FileStep {
    operation: &'static str,
    sender: mpsc::Sender<Finished>,
}

impl FileStep {
    /// Called from an Apply callback after the preparatory worker finishes.
    pub(crate) fn begin(
        world: &mut World,
        operation: &'static str,
        start: impl FnOnce(&mut World, Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let (sender, receiver) = mpsc::channel();
        start(world, Self { operation, sender })?;
        world.resource_mut::<ProjectState>().running = Some(Running {
            operation,
            sequence: None,
            worker: None,
            task: Mutex::new(receiver),
        });
        Ok(())
    }

    pub(crate) fn fail(self, message: String) {
        let _ = self.sender.send(Finished::Other {
            operation: self.operation,
            result: Err(message),
        });
    }

    pub(crate) fn resume(
        self,
        world: &mut World,
        notice: &str,
        work: impl FnOnce() -> Result<Apply, String> + Send + 'static,
    ) {
        let operation = self.operation;
        let mut state = world.resource_mut::<ProjectState>();
        let running = state.running.as_mut().expect("active scene step");
        debug_assert_eq!(running.operation, operation);
        debug_assert!(running.worker.is_none());
        match file_worker(self.sender.clone(), move || Finished::Other {
            operation,
            result: work(),
        }) {
            Ok(thread) => {
                running.worker = Some(thread);
                state.notice = Some(notice.into());
                send_state(world);
            }
            Err(message) => self.fail(message),
        }
    }
}
