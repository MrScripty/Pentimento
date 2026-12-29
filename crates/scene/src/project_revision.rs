//! Compare the authoritative document at file boundaries. An event counter
//! would miss edits made directly to scene components by an embedding host.
use super::*;
use painting::pixel_codec::{BlobWriter, with_blob_writer};

/// Opaque identity of one editable state in a particular project generation.
/// Compare tokens within the same world. Undoing an edit can restore a token.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ProjectRevision {
    generation: u64,
    content: blake3::Hash,
}

impl ProjectRevision {
    /// Content identifier for a machine-readable response or conditional edit.
    pub fn content_id(&self) -> String {
        self.content.to_hex().to_string()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Default)]
struct Arrays {
    hash: blake3::Hasher,
    next: u32,
}

impl Arrays {
    fn begin(&mut self, stride: usize, bytes: usize) -> Result<u32, String> {
        let id = self.next;
        self.next = id
            .checked_add(1)
            .ok_or("Project array identifiers exhausted")?;
        self.hash.update(&(stride as u64).to_le_bytes());
        self.hash.update(&(bytes as u64).to_le_bytes());
        Ok(id)
    }
}

impl BlobWriter for Arrays {
    fn write(&mut self, bytes: &[u8], stride: usize) -> Result<u32, String> {
        let id = self.begin(stride, bytes.len())?;
        self.hash.update(bytes);
        Ok(id)
    }

    fn write_blocks(
        &mut self,
        blocks: &[painting::block_codec::StoredBlock],
        stride: usize,
    ) -> Result<u32, String> {
        // Hash the same bytes in the same order whether a layer is active,
        // resting or loaded from another platform's encoder.
        let bytes = blocks.iter().map(|b| b.byte_len()).sum();
        let id = self.begin(stride, bytes)?;
        let mut scratch = Vec::new();
        for block in blocks {
            scratch.resize(block.byte_len(), 0);
            if !block.unpack(&mut scratch) {
                return Err("Cannot read a packed paint layer for the project revision".into());
            }
            self.hash.update(&scratch);
        }
        Ok(id)
    }
}

impl ProjectDocument {
    pub(super) fn revision(&self, generation: u64) -> Result<ProjectRevision, String> {
        let mut metadata = blake3::Hasher::new();
        let (result, arrays) = with_blob_writer(Arrays::default(), || {
            serde_json::to_writer(&mut metadata, self)
        });
        result.map_err(|e| format!("Cannot identify project revision: {e}"))?;
        metadata.update(arrays.hash.finalize().as_bytes());
        Ok(ProjectRevision {
            generation,
            content: metadata.finalize(),
        })
    }
}

/// Capture a comparable revision, including geometry, image data and settings.
/// This visits the full editable document. Use at operation boundaries.
/// Returns an error while a stroke, file operation or queued edit is pending.
pub fn project_revision(world: &mut World) -> Result<ProjectRevision, String> {
    save_ready(world)?;
    capture(world)?.0.revision(project_generation(world))
}

/// Compare the current document with the last successful save or installation.
/// Failure to capture the current state never counts as permission to discard it.
pub fn project_has_unsaved_changes(world: &mut World) -> Result<bool, String> {
    let current = project_revision(world)?;
    Ok(world
        .get_resource::<ProjectState>()
        .and_then(ProjectState::saved_revision)
        != Some(current))
}

impl ProjectState {
    /// Mark a host-owned snapshot as durably stored. Call only for the latest
    /// successful explicit write. Edits made after capture remain unsaved.
    /// An acknowledgment from before New or Open cannot mark its replacement.
    pub fn acknowledge_save(&mut self, captured: ProjectRevision) -> Result<(), String> {
        if captured.generation != self.generation {
            return Err("Another project is now open. Its saved state is unchanged.".into());
        }
        self.saved_revision = Some(captured);
        Ok(())
    }

    /// A recovery copy has no ordinary save yet.
    pub fn mark_recovered(&mut self) {
        self.saved_revision = None;
    }

    /// The revision acknowledged by the last successful Save, New or Open.
    pub fn saved_revision(&self) -> Option<ProjectRevision> {
        self.saved_revision
    }

    /// Includes a save queued behind the current stroke.
    pub fn file_operation_pending(&self) -> bool {
        self.running.is_some() || self.waiting.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use painting::plane::Plane;

    #[test]
    fn revision_tracks_texels_across_packing_storage_and_edits() {
        fn identify(plane: &Plane<[f32; 4]>) -> blake3::Hash {
            let (result, arrays) =
                with_blob_writer(Arrays::default(), || serde_json::to_vec(plane));
            result.unwrap();
            arrays.hash.finalize()
        }
        let mut plane = Plane::from(vec![[0.5, -0.0, 0., 1.]; 128 * 1024 + 1]);
        let solid = identify(&plane);
        plane.pack();
        assert!(plane.rest());
        assert_eq!(identify(&plane), solid);
        plane[1][1] = 0.;
        let stroke = identify(&plane);
        assert_ne!(solid, stroke);
        plane.pack();
        assert!(plane.rest());
        assert_eq!(identify(&plane), stroke);
        assert!(!plane.is_open());
    }
}
