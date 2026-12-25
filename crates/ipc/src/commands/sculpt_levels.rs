//! Detail levels of the sculpted object. Each has four times the faces of the one
//! below, and users count them from 1.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SculptLevelChange {
    /// Sculpt on another level. The detail of higher levels follows its shape.
    Show { level: u32 },
    /// Subdivide the highest level into a new one, and show that.
    Add,
    /// Remove the levels above the shown one.
    DeleteHigher,
    /// Remove the levels below the shown one.
    DeleteLower,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SculptLevels {
    /// The shown level, from 1 to `total`.
    pub current: u32,
    /// 1 for an object without further levels.
    pub total: u32,
    /// Faces that one more level would have.
    pub next_faces: usize,
    /// Faces for which there is memory now, roughly.
    pub max_faces: usize,
}

impl SculptLevels {
    /// Whether the object has more than one level. Strokes then add no triangles.
    pub fn exist(&self) -> bool {
        self.total > 1
    }

    pub fn can_add(&self) -> bool {
        self.next_faces <= self.max_faces
    }
}

impl Default for SculptLevels {
    fn default() -> Self {
        Self {
            current: 1,
            total: 1,
            next_faces: 0,
            max_faces: 0,
        }
    }
}
