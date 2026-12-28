//! Memory still needed after decoding a file, or to install a snapshot in
//! another world while a caller keeps the original revision alive.

use super::{ObjectDocument, PreparedObject, ProjectDocument, StorageDocument};
use painting::memory::Workspace;
use std::sync::Arc;

impl ProjectDocument {
    pub(super) fn workspace(&self) -> Workspace {
        let mut work = Workspace::default();
        work.keep::<PreparedObject>(self.objects.len());
        for image in &self.textures {
            work.retained = work.retained.saturating_add(image.restore_bytes());
        }
        for object in &self.objects {
            work.include(object.geometry_workspace(Arc::strong_count(object) > 1));
            work.include(object.paint_workspace());
        }
        work
    }
}

impl ObjectDocument {
    fn geometry_workspace(&self, shared: bool) -> Workspace {
        let mut work = Workspace::default();
        // Arc::unwrap_or_clone moves the buffers from a freshly opened project.
        // A shared object makes its mesh and rig shared at unwrap time too.
        if let Some(mesh) = &self.mesh
            && (shared || Arc::strong_count(mesh) > 1)
        {
            work.retained = mesh.byte_count();
        }
        if let Some(animation) = &self.animation
            && (shared || Arc::strong_count(animation) > 1)
        {
            work.retained = work.retained.saturating_add(animation.byte_count());
        }
        #[cfg(feature = "sculpting")]
        if let Some(surface) = &self.surface
            && self.mesh.is_none()
        {
            work.include(surface.0.render_workspace());
        }
        #[cfg(feature = "mesh_editing")]
        if let Some(polygons) = &self.polygons {
            work.include(polygons.restore_workspace());
        }
        work
    }

    fn paint_workspace(&self) -> Workspace {
        let mut work = Workspace::default();
        if let Some(c) = &self.canvas {
            let texels = u64::from(c.layers.width) * u64::from(c.layers.height);
            // A working surface per editable layer and one for the composite.
            let bytes = texels.saturating_mul(16);
            work.include(Workspace {
                retained: bytes.saturating_mul(c.layers.layers.len() as u64 + 1),
                temporary: bytes,
            });
        }
        if let Some(projection) = &self.projection
            && !projection.layers.is_empty()
        {
            let (w, h) = projection.resolution;
            let texels = u64::from(w) * u64::from(h);
            // Working surface, two display copies and a transient composite.
            work.include(Workspace {
                retained: texels.saturating_mul(24),
                temporary: texels.saturating_mul(16),
            });
        }
        if let Some((_, StorageDocument::Uv(w, h))) = &self.paintable {
            let texels = u64::from(*w) * u64::from(*h);
            // The active stroke surface, display texture and shared display bytes.
            let mut uv = Workspace {
                retained: texels.saturating_mul(24),
                temporary: 0,
            };
            if let Some(d) = &self.uv_layers {
                uv.keep::<f32>(d.value_count().saturating_sub(d.stored_count()));
                uv.temporary = texels.saturating_mul(20);
            }
            work.include(uv);
        }
        work
    }
}
