//! Time edits work on a detached rig. Transfer whole tuples, including both
//! derivatives of cubic keys and every shape's weight, without resampling.
use super::{Clip, Cursor, Interpolation, Rig, Target, Track, valid_name};

#[derive(Clone, Copy)]
pub(super) enum Transfer {
    Move,
    Copy,
}

impl Rig {
    pub(super) fn clip_mut(&mut self, name: &str) -> Result<&mut Clip, String> {
        self.clips
            .iter_mut()
            .find(|c| c.name == name)
            .ok_or_else(|| "Unknown animation clip".into())
    }

    pub(super) fn copy_clip(&mut self, clip: &str, name: &str) -> Result<(), String> {
        valid_name(name)?;
        if self.clips.iter().any(|c| c.name == name) {
            return Err("Choose a new name for the copied clip".into());
        }
        let mut copy = self.clip_mut(clip)?.clone();
        copy.name = name.to_owned();
        self.clips.push(copy);
        Ok(())
    }

    pub(super) fn transfer(
        &mut self,
        clip: &str,
        seconds: f32,
        to_seconds: f32,
        target: Option<Target>,
        kind: Transfer,
    ) -> Result<(), String> {
        if ![seconds, to_seconds]
            .iter()
            .all(|s| s.is_finite() && *s >= 0.)
            || seconds == to_seconds
        {
            return Err("Choose two different nonnegative times in seconds".into());
        }
        let mut matched = false;
        for track in &mut self.clip_mut(clip)?.tracks {
            if target.is_some_and(|t| t != track.target) {
                continue;
            }
            let i = track.times.partition_point(|t| *t < seconds);
            if track.times.get(i) != Some(&seconds) {
                continue;
            }
            let at = track.times.partition_point(|t| *t < to_seconds);
            if track.times.get(at) == Some(&to_seconds) {
                return Err(
                    "A channel already has a key at the destination. Choose a different time."
                        .into(),
                );
            }
            track.transfer(i, at, to_seconds, kind)?;
            matched = true;
        }
        if !matched {
            return Err("There is no matching key at that time".into());
        }
        Ok(())
    }

    pub(super) fn retime(
        &mut self,
        name: &str,
        duration: f32,
        cursor: &mut Option<Cursor>,
    ) -> Result<(), String> {
        let clip = self.clip_mut(name)?;
        let end = clip
            .tracks
            .iter()
            .filter_map(|t| t.times.last())
            .copied()
            .fold(0., f32::max);
        if end <= 0. || duration <= 0. || !duration.is_finite() {
            return Err("Use a positive duration and a clip with a key after zero seconds".into());
        }
        // Divide in f64 so durations far apart in scale do not overflow
        // before multiplying by a key time or a tangent component.
        let ratio = f64::from(duration) / f64::from(end);
        let scaled = |t: f32| (f64::from(t) * ratio) as f32;
        for track in &mut clip.tracks {
            for t in &mut track.times {
                *t = scaled(*t);
            }
            if track.times.windows(2).any(|p| p[0] >= p[1]) {
                return Err(
                    "The new duration places two keys at the same time. Use a longer duration."
                        .into(),
                );
            }
            if track.interpolation == Interpolation::CubicSpline {
                let stride = track.values.len() / track.times.len();
                let width = stride / 3;
                for tuple in track.values.chunks_exact_mut(stride) {
                    let (incoming, tail) = tuple.split_at_mut(width);
                    for derivative in incoming.iter_mut().chain(&mut tail[width..]) {
                        *derivative = (f64::from(*derivative) / ratio) as f32;
                        if !derivative.is_finite() {
                            return Err("A cubic tangent overflows at this duration. Use a longer duration.".into());
                        }
                    }
                }
            }
        }
        if let Some(c) = cursor.as_mut().filter(|c| c.clip == name) {
            c.seconds = scaled(c.seconds);
        }
        Ok(())
    }
}

impl Track {
    fn transfer(
        &mut self,
        from: usize,
        at: usize,
        seconds: f32,
        kind: Transfer,
    ) -> Result<(), String> {
        let stride = self.values.len() / self.times.len();
        let start = from * stride;
        match kind {
            Transfer::Copy => {
                self.times
                    .try_reserve(1)
                    .map_err(|_| "Not enough memory to copy a key")?;
                self.values
                    .try_reserve(stride)
                    .map_err(|_| "Not enough memory to copy a key")?;
                self.times.insert(at, seconds);
                self.values.extend_from_within(start..start + stride);
                self.values[at * stride..].rotate_right(stride);
            }
            Transfer::Move => {
                self.times[from] = seconds;
                if at > from {
                    self.times[from..at].rotate_left(1);
                    self.values[start..at * stride].rotate_left(stride);
                } else {
                    self.times[at..=from].rotate_right(1);
                    self.values[at * stride..start + stride].rotate_right(stride);
                }
            }
        }
        Ok(())
    }
}
