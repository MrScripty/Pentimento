//! One paused CPU accumulator per worker. Only a successful scene/material
//! replacement can change its geometry, and both operations retire the job.
use super::{Code, Failure, Format, Render, Session, limits};
use crate::shot::native::Paused;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) struct Active {
    id: u64,
    state: Paused,
}

impl Active {
    pub(super) fn info(&self) -> Value {
        json!({"job_id":self.id,"progress":self.state.progress()})
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    #[serde(rename = "op")]
    _op: String,
    job_id: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    #[serde(rename = "op")]
    _op: String,
    job_id: u64,
    samples: u32,
    format: Option<Format>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    #[serde(rename = "op")]
    _op: String,
    job_id: u64,
    format: Format,
}

fn failed(reason: String) -> Failure {
    Failure::new(Code::RenderFailed, reason)
}

impl Session {
    pub(super) fn begin(&mut self, raw: &str) -> Result<Value, Failure> {
        limits::render(raw)?;
        // No delivery format is fixed until the client requests a preview or final frame.
        let command: Render<Option<Format>> = serde_json::from_str(raw)?;
        if command.format.is_some() {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Supply format on advance or finish",
            ));
        }
        let (_, job) = command.resolve(&self.defaults, super::MAX_PIXELS)?;
        let id = self.job_id.checked_add(1).ok_or_else(Failure::limit)?;
        let renderer = self
            .renderer
            .as_mut()
            .ok_or_else(|| Failure::new(Code::NoScene, "Load a scene before rendering"))?;
        let run = renderer
            .progressive(&job, &format!("session-{id}"))
            .map_err(failed)?;
        let active = Active {
            id,
            state: run.pause(),
        };
        let reply = active.info();
        self.job_id = id;
        self.active = Some(active);
        Ok(reply)
    }

    fn active(&self, id: u64) -> Result<&Active, Failure> {
        self.active
            .as_ref()
            .filter(|active| active.id == id)
            .ok_or_else(|| Failure::new(Code::InvalidHandle, "Unknown progressive job"))
    }

    pub(super) fn step(&mut self, raw: &str) -> Result<Value, Failure> {
        let Step {
            job_id,
            samples,
            format,
            ..
        } = serde_json::from_str(raw)?;
        if samples > super::MAX_SAMPLES {
            return Err(Failure::limit());
        }
        let active = self.active(job_id)?;
        if let Some(format) = format {
            self.check_format(format, active.state.job().output_space, false)?;
        }
        let renderer = self
            .renderer
            .as_mut()
            .ok_or_else(|| Failure::new(Code::NoScene, "No scene"))?;
        let mut active = self
            .active
            .take()
            .ok_or_else(|| Failure::new(Code::InvalidHandle, "Job expired"))?;
        let mut run = active.state.attach(renderer);
        let result = run
            .advance(samples, |_| true)
            .and_then(|_| format.map(|_| run.preview()).transpose());
        active.state = run.pause();
        let mut reply = active.info();
        self.active = Some(active);
        if let (Some(fmt), Some(frame)) = (format, result.map_err(failed)?) {
            reply["frame"] = self.output(fmt, &frame)?;
        }
        Ok(reply)
    }

    pub(super) fn finish(&mut self, raw: &str) -> Result<Value, Failure> {
        let Finish { job_id, format, .. } = serde_json::from_str(raw)?;
        let active = self.active(job_id)?;
        if !active.state.progress().complete {
            return Err(Failure::new(
                Code::InvalidRequest,
                "Advance to completion before finishing",
            ));
        }
        let job = active.state.job();
        if job.passes
            && !matches!(format, Format::ExrChunks)
            && u64::from(job.settings.width) * u64::from(job.settings.height)
                > super::MAX_PASS_PIXELS
        {
            return Err(Failure::limit());
        }
        self.check_format(
            format,
            active.state.job().output_space,
            active.state.job().passes,
        )?;
        let renderer = self
            .renderer
            .as_mut()
            .ok_or_else(|| Failure::new(Code::NoScene, "No scene"))?;
        let active = self
            .active
            .take()
            .ok_or_else(|| Failure::new(Code::InvalidHandle, "Job expired"))?;
        let frame = active
            .state
            .attach(renderer)
            .finish(|_, _| true)
            .map_err(failed)?
            .ok_or_else(|| Failure::new(Code::RenderFailed, "Cancelled during finish"))?;
        self.output(format, &frame)
    }

    pub(super) fn cancel(&mut self, raw: &str) -> Result<Value, Failure> {
        let cmd: Action = serde_json::from_str(raw)?;
        self.active(cmd.job_id)?;
        self.active = None;
        Ok(json!({"cancelled":cmd.job_id}))
    }
}
