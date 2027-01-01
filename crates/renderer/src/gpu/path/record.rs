//! Pictures whose light is kept apart by source and lobe, for the Light Mixer. Such a
//! record takes hundreds of bytes for a pixel, so a picture is traced in bands of rows.
use super::*;

/// The sum of places, the object and the number of paths come before the light.
pub(crate) const HEAD: usize = 5;
/// Bytes of the records of a band, and of the list for other objects in the same pixels.
const BAND: u64 = 256 << 20;
const LIST: u64 = 256 << 20;
/// Numbers before the records of the list.
const LIST_HEAD: u64 = 16;

/// Records that came back: those of whole rows from a pixel on, or some of the list, which
/// begin with their pixel, counted from the same one.
pub(crate) enum Records<'a> {
    Rows(usize, &'a [u32]),
    Others(usize, &'a [u32]),
}

pub(super) struct Recorder {
    pub pipeline: ComputePipeline,
    pub parts: Buffer,
    pub others: Buffer,
    /// Rows of a band, and how many records the list takes.
    rows: u32,
    room: u64,
}

impl Recorder {
    pub fn new(engine: &Engine, [width, height]: [u32; 2], record: usize) -> Result<Self, String> {
        let gpu = &engine.gpu;
        let bytes = record as u64 * 4;
        let group = u64::from(width) * u64::from(GROUP);
        let rows = (BAND / (bytes * u64::from(width))) as u32 / GROUP * GROUP;
        let rows = rows
            .clamp(GROUP, height.next_multiple_of(GROUP))
            .min(height);
        let room = (LIST / bytes).max(2 * group);
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_SRC;
        let band = u64::from(width) * u64::from(rows) * bytes;
        Ok(Self {
            pipeline: engine.recorder()?,
            parts: gpu.buffer("Light of each source", band, usage)?,
            others: gpu.buffer(
                "Light of other objects",
                LIST_HEAD + room * bytes,
                usage | BufferUsages::COPY_DST,
            )?,
            rows,
            room,
        })
    }
}

impl Run {
    /// Trace the whole picture and hand over the light of each source. False if `progress`,
    /// which learns the finished rows, gives up.
    pub fn record(
        &mut self,
        mut take: impl FnMut(Records) -> Result<(), String>,
        mut progress: impl FnMut(usize) -> bool,
    ) -> Result<bool, String> {
        let kept = self
            .recorder
            .take()
            .ok_or("This picture keeps no records")?;
        let (width, height) = (self.view.width, self.view.height);
        let record = u64::from(self.view.record);
        let group = u64::from(width) * u64::from(GROUP);
        self.most_samples = MOST_SAMPLES.min((kept.room / 2 / group) as u32).max(1);
        let mut top = 0;
        while top < height {
            let rows = kept.rows.min(height - top);
            let first = top as usize * width as usize;
            self.window = [top, top + rows];
            (self.view.band, self.view.row, self.view.sample) = (top, top, 0);
            let mut listed = self.list(&kept, first, 0, &mut take)?;
            while !self.is_complete() {
                let share = f64::from(self.view.sample) / f64::from(self.target);
                if !progress(top as usize + (f64::from(rows) * share) as usize) {
                    return Ok(false);
                }
                // Every path may meet another object.
                if listed > kept.room / 2 {
                    listed = self.list(&kept, first, listed, &mut take)?;
                }
                self.most = kept.room - listed;
                self.step()?;
                let count = self.gpu.read(&[(&kept.others, 0, LIST_HEAD)])?;
                listed = u64::from(words(&count[0])[0]);
                if listed > kept.room {
                    return Err("The GPU found more objects than its list takes".into());
                }
            }
            self.list(&kept, first, listed, &mut take)?;
            let count = u64::from(width) * u64::from(rows) * record;
            let bytes = (count * 4).next_multiple_of(16).min(kept.parts.size());
            let parts = self.gpu.read(&[(&kept.parts, 0, bytes)])?;
            take(Records::Rows(first, &words(&parts[0])[..count as usize]))?;
            top += rows;
        }
        (self.window, self.view.row) = ([0, height], 0);
        Ok(true)
    }

    /// Hand over the list, and empty it.
    fn list(
        &self,
        kept: &Recorder,
        first: usize,
        listed: u64,
        take: &mut impl FnMut(Records) -> Result<(), String>,
    ) -> Result<u64, String> {
        if listed > 0 {
            let count = listed * u64::from(self.view.record);
            let bytes = (count * 4)
                .next_multiple_of(16)
                .min(kept.others.size() - LIST_HEAD);
            let values = self.gpu.read(&[(&kept.others, LIST_HEAD, bytes)])?;
            take(Records::Others(first, &words(&values[0])[..count as usize]))?;
        }
        self.gpu
            .queue
            .write_buffer(&kept.others, 0, &[0; LIST_HEAD as usize]);
        Ok(0)
    }
}

fn words(values: &[[f32; 4]]) -> &[u32] {
    bytemuck::cast_slice(values)
}
