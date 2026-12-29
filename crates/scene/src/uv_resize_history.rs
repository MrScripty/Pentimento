//! Within one resolution the painting crate owns pixel and layer history.
//! Crossing a size change also exchanges the scene's base image and bindings.
//! Keep the actual previous stack so a downsample can be undone bit for bit.
use super::*;
use std::collections::VecDeque;

struct Size {
    layers: UvLayers,
    original: Option<Handle<Image>>,
    original_bytes: Option<painting::plane::Plane<u8>>,
}

impl Size {
    fn bytes(&self) -> usize {
        self.layers
            .history_bytes()
            .saturating_add(self.layers.document().held())
            .saturating_add(self.original_bytes.as_ref().map_or(0, |p| p.len()))
    }
    fn check(&self, world: &World) -> Result<(), String> {
        let d = self.layers.document();
        let size = (d.width, d.height);
        crate::graphics_limits::texture(size, crate::graphics_limits::texture_edge(world))?;
        painting::memory::room_for(u64::from(size.0) * u64::from(size.1) * 64)
            .map_err(|why| format!("Cannot restore that texture size. {why}"))?;
        if let Some(handle) = &self.original {
            let original = world
                .resource::<Assets<Image>>()
                .get(handle)
                .ok_or("Missing original texture")?;
            if (original.width(), original.height()) != size
                || original.data.as_deref() != self.original_bytes.as_deref()
            {
                return Err("The original texture changed outside the painting tools".into());
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Sizes {
    undo: VecDeque<Size>,
    redo: VecDeque<Size>,
}

impl Sizes {
    fn side(&mut self, redo: bool) -> &mut VecDeque<Size> {
        if redo { &mut self.redo } else { &mut self.undo }
    }

    pub(crate) fn steps(&self, redo: bool) -> usize {
        let side = if redo { &self.redo } else { &self.undo };
        side.iter()
            .map(|s| 1 + s.layers.undo_count() + s.layers.redo_count())
            .sum()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.undo
            .iter()
            .chain(&self.redo)
            .map(Size::bytes)
            .fold(0, usize::saturating_add)
    }

    pub(crate) fn clear_redo(&mut self) {
        self.redo.clear();
    }

    /// Evict the furthest stroke before evicting the resize it predates.
    pub(crate) fn evict_oldest(&mut self) -> bool {
        let side = self.side(self.undo.is_empty());
        if let Some(size) = side.front_mut() {
            if !size.layers.evict_oldest() {
                side.pop_front();
            }
            true
        } else {
            false
        }
    }
}

pub(super) fn commit(
    world: &mut World,
    entity: Entity,
    id: u32,
    document: UvLayersDocument,
    original: Option<Handle<Image>>,
) -> Result<(), String> {
    swap(world, entity, id, Some((document, original)), false)
}

pub(crate) fn exchange(
    world: &mut World,
    entity: Entity,
    id: u32,
    redo: bool,
) -> Option<Result<(), String>> {
    let r = world.resource::<MeshPaintingResource>();
    if r.sizes.get(&id)?.steps(redo) == 0 {
        return None;
    }
    Some(swap(world, entity, id, None, redo))
}

/// Take the old bindings out of the owner's invalidation path only after
/// preflight. On a rejection the same cursor and stack remain installed.
fn swap(
    world: &mut World,
    entity: Entity,
    id: u32,
    new: Option<(UvLayersDocument, Option<Handle<Image>>)>,
    redo: bool,
) -> Result<(), String> {
    let r = world.resource::<MeshPaintingResource>();
    if r.has_active_stroke() || r.has_projection_preview() || r.history_conflicted(id) {
        return Err("Finish or cancel the stroke or projection preview first".into());
    }
    let original = world
        .get::<MeshPaintTexture>(entity)
        .ok_or("Missing paint texture")?
        .original_texture
        .clone();
    let original_bytes = r.shared_original_bytes.get(&id).cloned().flatten();
    let mut r = world.resource_mut::<MeshPaintingResource>();
    let mut history = r.sizes.remove(&id).unwrap_or_default();
    let result = (|| {
        let fresh = new.is_some();
        let (document, texture) = if let Some(new) = new {
            new
        } else {
            let size = history
                .side(redo)
                .back()
                .ok_or("Missing previous paint resolution")?;
            size.check(world)?;
            (size.layers.document().clone(), size.original.clone())
        };
        let mut previous = world
            .resource_mut::<MeshPaintingResource>()
            .uv_layers
            .remove(&id)
            .ok_or("Missing editable layers")?;
        if let Err(error) = replace(world, entity, document, texture) {
            world
                .resource_mut::<MeshPaintingResource>()
                .uv_layers
                .insert(id, previous);
            return Err(error);
        }
        if fresh {
            previous.clear_redo();
            history.clear_redo();
        } else {
            let mut saved = history.side(redo).pop_back().expect("checked above");
            saved.layers.reserve_ids(&previous);
            world
                .resource_mut::<MeshPaintingResource>()
                .uv_layers
                .insert(id, saved.layers);
        }
        let destination = if fresh || redo {
            &mut history.undo
        } else {
            &mut history.redo
        };
        destination.push_back(Size {
            layers: previous,
            original,
            original_bytes,
        });
        Ok(())
    })();
    let mut r = world.resource_mut::<MeshPaintingResource>();
    r.sizes.insert(id, history);
    if result.is_ok() {
        r.trim_shared_history(id);
    }
    result
}
