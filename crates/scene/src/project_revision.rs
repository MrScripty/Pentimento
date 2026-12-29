//! Compare the authoritative document at file boundaries. An event counter
//! would miss edits made directly to scene components by an embedding host.
use super::*;
use painting::block_codec::{StoredBlock, block_size};
use painting::pixel_codec::{BlobWriter, with_blob_writer};
use painting::threads;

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
    /// Identify an array by the hashes of its blocks, so that several cores can share
    /// the work. `block` gives the hash of one block of [`block_size`] bytes.
    fn blocks(
        &mut self,
        bytes: usize,
        stride: usize,
        block: impl Fn(usize) -> Option<blake3::Hash> + Sync,
    ) -> Result<u32, String> {
        let id = self.begin(stride, bytes)?;
        let size = block_size(stride.max(1));
        let threads = threads::for_layers(bytes, size);
        for hash in threads::in_order(threads, bytes.div_ceil(size), block) {
            let hash = hash.ok_or("Cannot read a packed paint layer for the project revision")?;
            self.hash.update(hash.as_bytes());
        }
        Ok(id)
    }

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
        let size = block_size(stride.max(1));
        self.blocks(bytes.len(), stride, |i| {
            Some(blake3::hash(
                &bytes[i * size..bytes.len().min((i + 1) * size)],
            ))
        })
    }

    fn write_blocks(&mut self, blocks: &[StoredBlock], stride: usize) -> Result<u32, String> {
        // Hash the same bytes in the same order whether a layer is active,
        // resting or loaded from another platform's encoder.
        let bytes = blocks.iter().map(|b| b.byte_len()).sum();
        self.blocks(bytes, stride, |i| {
            let block = blocks.get(i)?;
            let mut bytes = vec![0; block.byte_len()];
            block.unpack(&mut bytes).then(|| blake3::hash(&bytes))
        })
    }
}

impl ProjectDocument {
    /// Identify what a person would lose with the document. How they look at it and
    /// what the next stroke would be like are saved too, but changing only that is no
    /// edit. Neither are counters, and the version, which follow from the rest.
    pub(super) fn revision(&self, generation: u64) -> Result<ProjectRevision, String> {
        let Self {
            format: _,
            version: _,
            next_object_id: _,
            next_plane_id: _,
            next_mesh_id: _,
            next_stroke_id: _,
            object_counter: _,
            objects,
            textures,
            brush: _,
            active_canvas: _,
            uv_receiver: _,
            live_projection: _,
            view: _,
            lighting,
            ambient_occlusion,
            mesh_brush: _,
            look,
        } = self;
        let edits = (objects, textures, lighting, ambient_occlusion, look);
        let mut metadata = blake3::Hasher::new();
        let (result, arrays) = with_blob_writer(Arrays::default(), || {
            serde_json::to_writer(&mut metadata, &edits)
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
/// The camera, the brush and other choices for the next action are left out.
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

/// Take the scene that the host set up as the project nobody has changed yet. Without
/// that, a new project would ask to be saved before anything was done. Returns the
/// revision, unless the scene is still busy. Later calls change nothing.
pub fn begin_project(world: &mut World) -> Option<ProjectRevision> {
    world.init_resource::<ProjectState>();
    let state = world.resource::<ProjectState>();
    let is_new = state.generation == 0 && state.owned.is_none() && state.saved_revision.is_none();
    let revision = project_revision(world).ok()?;
    if is_new {
        world.resource_mut::<ProjectState>().saved_revision = Some(revision);
    }
    Some(revision)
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
        // Blocks are hashed apart. Their order still counts.
        let swapped = Plane::from([[1.; 4], [0.; 4]].map(|v| vec![v; 65536]).concat());
        let ordered = Plane::from([[0.; 4], [1.; 4]].map(|v| vec![v; 65536]).concat());
        assert_ne!(identify(&swapped), identify(&ordered));
    }
}
