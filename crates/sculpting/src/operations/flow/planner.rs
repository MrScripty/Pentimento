//! Results for settings that keep changing, all from one original.

use super::coarsen::Reducer;
use super::prepare::Base;
use super::{
    Effort, FlowSettings, GuideCurve, Made, Original, Rebuilt, ReduceSettings, run, specks,
};
use crate::chunking::ChunkedMesh;
use crate::operations::{Cancel, OperationError};
use std::sync::Arc;

/// What to make of an original.
#[derive(Debug, Clone, PartialEq)]
pub enum Rebuild {
    Flow(FlowSettings, Vec<GuideCurve>),
    Reduce(ReduceSettings),
}

/// Keeps what results of one original have in common, so that the next one is quick. No
/// result depends on those before.
pub struct Planner {
    bases: Bases,
    /// The same for rough versions, from an original of fewer triangles.
    rough: Bases,
    reducer: Reducer,
}

impl Planner {
    pub fn new(mesh: &ChunkedMesh, cancel: &Cancel) -> Result<Self, OperationError> {
        let original = Original::of(mesh)?;
        cancel.check()?;
        let rough = rough(&original, cancel)?;
        Ok(Self {
            bases: Bases::new(Arc::clone(&original)),
            rough: Bases::new(rough),
            reducer: Reducer::new(original),
        })
    }

    /// The same as a single run from the original makes.
    pub fn finished(
        &mut self,
        rebuild: &Rebuild,
        cancel: &Cancel,
    ) -> Result<Rebuilt, OperationError> {
        match rebuild {
            Rebuild::Flow(settings, guides) => {
                run(&mut self.bases, settings, guides, Effort::Full, cancel)
            }
            Rebuild::Reduce(settings) => self.reducer.reduced(settings, cancel),
        }
    }

    /// A rough version of the result, which takes much less time, or `None` if there is
    /// no such version.
    pub fn draft(
        &mut self,
        rebuild: &Rebuild,
        cancel: &Cancel,
    ) -> Result<Option<Rebuilt>, OperationError> {
        match rebuild {
            Rebuild::Flow(settings, guides) => {
                run(&mut self.rough, settings, guides, Effort::Draft, cancel).map(Some)
            }
            Rebuild::Reduce(_) => Ok(None),
        }
    }
}

/// Triangles that are enough to see where the faces of a result come to lie.
const ROUGH: usize = 150_000;

/// An original of about [`ROUGH`] triangles for rough versions, so that they take the same
/// time however large the object is.
fn rough(original: &Arc<Original>, cancel: &Cancel) -> Result<Arc<Original>, OperationError> {
    /// Triangles of a working surface for each face of a result.
    const FOR_FACE: usize = 9;
    if original.face_count() <= ROUGH * 3 / 2 {
        return Ok(Arc::clone(original));
    }
    let unit = (FOR_FACE as f32 / ROUGH as f32).sqrt();
    let base = Base::new(original, unit, specks::SMALLEST, true, 1.0, cancel)?;
    let made = Made::new(&base, base.surface());
    let made = made.finish(original, Effort::Draft)?;
    cancel.check()?;
    Original::of(&made.mesh)
}

/// What the working surface before any sizes and guides depends on.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct BaseSettings {
    /// Length of an edge of the result as the original measures it.
    pub unit: f32,
    /// Area of the smallest part to remesh, in faces.
    pub smallest: f32,
    pub sharp_edges: bool,
    pub detail: f32,
}

/// The last working surfaces of an original.
pub(super) struct Bases {
    pub original: Arc<Original>,
    known: Vec<(BaseSettings, Arc<Base>)>,
}

impl Bases {
    /// As many as looking for a distance goes through.
    const KEPT: usize = 4;

    pub fn new(original: Arc<Original>) -> Self {
        let known = Vec::new();
        Self { original, known }
    }

    pub fn get(
        &mut self,
        settings: BaseSettings,
        cancel: &Cancel,
    ) -> Result<Arc<Base>, OperationError> {
        let known = self.known.iter().position(|(own, _)| *own == settings);
        let entry = match known {
            Some(index) => self.known.remove(index),
            None => {
                self.known.truncate(Self::KEPT - 1);
                let BaseSettings {
                    unit,
                    smallest,
                    sharp_edges,
                    detail,
                } = settings;
                let original = &self.original;
                let base = Base::new(original, unit, smallest, sharp_edges, detail, cancel)?;
                (settings, Arc::new(base))
            }
        };
        self.known.insert(0, entry);
        Ok(Arc::clone(&self.known[0].1))
    }
}
