//! Pictures, animations and light maps that are made one after another while the scene
//! is edited. See README.md.
use crate::OutboundUiMessages;
use bevy::prelude::*;
use pentimento_ipc::{
    BevyToUi, PictureRequest, QueuedJob, QueuedKind, QueuedPhase, RenderProfile,
    RenderQueueCommand, RenderQueueState, Renderer,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

mod bake;
mod worker;
use worker::Running;
pub(crate) use worker::Work;

/// Finished jobs that stay on the list.
const KEPT: usize = 50;
const MOST_WAITING: usize = 100;

struct Job {
    id: u32,
    kind: QueuedKind,
    path: PathBuf,
    phase: QueuedPhase,
    message: Option<String>,
}

#[derive(Resource, Default)]
struct RenderQueue {
    paused: bool,
    jobs: Vec<Job>,
    /// Work of jobs that did not begin yet, with their numbers. The locks only let
    /// systems share the queue.
    waiting: VecDeque<(u32, Mutex<Work>)>,
    running: Option<(u32, Running)>,
    last_id: u32,
    /// An interface asked for the state.
    wanted: bool,
    last: Option<RenderQueueState>,
}

pub(crate) struct RenderQueuePlugin;

impl Plugin for RenderQueuePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RenderQueue>()
            .add_systems(Last, (advance, publish).chain());
    }
}

pub(crate) fn dispatch(world: &mut World, command: &RenderQueueCommand) {
    if !world.contains_resource::<RenderQueue>() {
        return;
    }
    let (operation, added) = match command {
        RenderQueueCommand::AddPicture(request) => ("Render", picture(world, request)),
        RenderQueueCommand::AddAnimation(request) => (
            "Render",
            crate::project::queued_sequence(world, request)
                .map(|work| (QueuedKind::Animation, request.path.clone(), work)),
        ),
        RenderQueueCommand::AddBake(request) => ("BakeLight", bake::prepare(world, request)),
        other => return change(&mut world.resource_mut::<RenderQueue>(), other),
    };
    let mut queue = world.resource_mut::<RenderQueue>();
    let result = added.and_then(|(kind, path, work)| queue.add(kind, path.trim().into(), work));
    let success = result.is_ok();
    let message = result.unwrap_or_else(|message| message);
    if let Some(mut outbound) = world.get_resource_mut::<OutboundUiMessages>() {
        outbound.send(BevyToUi::ProjectOperationFinished {
            operation: operation.into(),
            success,
            message,
        });
    }
}

/// What `add` takes: the kind of work, the path of its file and the work itself.
type Prepared = (QueuedKind, String, Work);

fn picture(world: &mut World, request: &PictureRequest) -> Result<Prepared, String> {
    let path = PathBuf::from(request.path.trim());
    crate::export::tracer::Snapshot::is_exr(&path)?;
    folder(&path)?;
    let look = world
        .get_resource::<crate::look::SceneLook>()
        .ok_or("There are no render settings")?;
    let profile = RenderProfile {
        renderer: Renderer::PathTracer,
        width: request.width,
        height: request.height,
        transparent: request.transparent,
        ..look.render
    };
    profile.validate()?;
    let shot = crate::export::tracer::Snapshot::with_profile(world, profile)?;
    let replace = request.replace;
    let work: Work = Box::new(move |progress| {
        let saved = shot.save(&path, replace, progress)?;
        Ok(saved.then(|| format!("Saved {}", path.display())))
    });
    Ok((QueuedKind::Picture, request.path.clone(), work))
}

fn folder(path: &Path) -> Result<(), String> {
    path.parent()
        .is_some_and(Path::is_dir)
        .then_some(())
        .ok_or("The folder for the new file does not exist.".into())
}

impl RenderQueue {
    fn add(&mut self, kind: QueuedKind, path: PathBuf, work: Work) -> Result<String, String> {
        if self.waiting.len() >= MOST_WAITING {
            return Err(format!("{MOST_WAITING} jobs wait already."));
        }
        let open = |job: &&Job| {
            matches!(
                job.phase,
                QueuedPhase::Waiting | QueuedPhase::Running { .. }
            )
        };
        if self.jobs.iter().filter(open).any(|job| job.path == path) {
            return Err("Another job in the queue saves this file. Choose another name.".into());
        }
        self.last_id += 1;
        let id = self.last_id;
        let message = format!("Added {} to the queue", name(&path));
        self.jobs.push(Job {
            id,
            kind,
            path,
            phase: QueuedPhase::Waiting,
            message: None,
        });
        self.waiting.push_back((id, Mutex::new(work)));
        Ok(message)
    }

    fn job(&mut self, id: u32) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    fn state(&self) -> RenderQueueState {
        let job = |job: &Job| QueuedJob {
            id: job.id,
            kind: job.kind,
            name: name(&job.path),
            phase: job.phase.clone(),
            message: job.message.clone(),
        };
        RenderQueueState {
            paused: self.paused,
            jobs: self.jobs.iter().map(job).collect(),
        }
    }
}

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

fn change(queue: &mut RenderQueue, command: &RenderQueueCommand) {
    match command {
        RenderQueueCommand::GetState => (queue.wanted, queue.last) = (true, None),
        RenderQueueCommand::Pause(paused) => {
            queue.paused = *paused;
            if let Some((_, running)) = &queue.running {
                running.pause(*paused);
            }
        }
        RenderQueueCommand::Remove { id } => {
            if let Some((_, running)) = queue.running.as_ref().filter(|(now, _)| now == id) {
                // It leaves the list as cancelled, once the work has noticed.
                return running.cancel();
            }
            queue.waiting.retain(|(waiting, _)| waiting != id);
            queue.jobs.retain(|job| job.id != *id);
        }
        RenderQueueCommand::Clear => {
            let open = |job: &Job| {
                matches!(
                    job.phase,
                    QueuedPhase::Waiting | QueuedPhase::Running { .. }
                )
            };
            queue.jobs.retain(open);
        }
        RenderQueueCommand::AddPicture(_)
        | RenderQueueCommand::AddAnimation(_)
        | RenderQueueCommand::AddBake(_) => {}
    }
}

/// Follow the running job, and begin the next one.
fn advance(mut queue: ResMut<RenderQueue>) {
    if queue.running.is_none() && queue.waiting.is_empty() {
        return;
    }
    let queue = &mut *queue;
    if let Some((id, running)) = &mut queue.running {
        let id = *id;
        let (phase, message) = match running.result() {
            None => (running.phase(), None),
            Some(Ok(Some(saved))) => (QueuedPhase::Done, Some(saved)),
            Some(Ok(None)) => (QueuedPhase::Cancelled, None),
            Some(Err(message)) => (QueuedPhase::Failed, Some(message)),
        };
        if !matches!(phase, QueuedPhase::Running { .. }) {
            queue.running = None;
        }
        if let Some(job) = queue.job(id) {
            (job.phase, job.message) = (phase, message);
        }
        let finished = queue.jobs.len() - queue.waiting.len();
        if finished > KEPT && queue.running.is_none() {
            queue.jobs.remove(0);
        }
    }
    if queue.running.is_none()
        && !queue.paused
        && let Some((id, work)) = queue.waiting.pop_front()
    {
        let begun = Running::begin(work.into_inner().unwrap_or_else(PoisonError::into_inner));
        let failure = match begun {
            Ok(running) => {
                queue.running = Some((id, running));
                return;
            }
            Err(message) => message,
        };
        if let Some(job) = queue.job(id) {
            (job.phase, job.message) = (QueuedPhase::Failed, Some(failure));
        }
    }
}

fn publish(mut queue: ResMut<RenderQueue>, outbound: Option<ResMut<OutboundUiMessages>>) {
    let Some(mut outbound) = outbound.filter(|_| queue.wanted) else {
        return;
    };
    let now = queue.state();
    if queue.last.as_ref() != Some(&now) {
        queue.last = Some(now.clone());
        outbound.send(BevyToUi::RenderQueueChanged(now));
    }
}

#[cfg(test)]
mod tests;
