//! Stage the incoming assembly separately. No previously edited asset needs
//! to be reconstructed, copied or invalidated by adding a model.
use super::*;
use crate::ImportPlacement;
use bevy::camera::primitives::Aabb;

impl ObjectDocument {
    fn occupied(&self) -> Option<(Aabb, GlobalTransform)> {
        if self.hidden || self.canvas.is_some() || self.selectable.is_none() {
            return None;
        }
        let bounds = if let Some(surface) = &self.surface {
            Aabb::from_min_max(surface.0.bounds.min, surface.0.bounds.max)
        } else {
            Aabb::enclosing(
                self.mesh
                    .as_ref()?
                    .positions
                    .iter()
                    .copied()
                    .map(Vec3::from),
            )?
        };
        let place = Transform {
            translation: self.translation.into(),
            rotation: Quat::from_array(self.rotation),
            scale: self.scale.into(),
        };
        Some((bounds, GlobalTransform::from(place)))
    }
}

impl ProjectDocument {
    pub(super) fn import_file(
        &mut self,
        path: &Path,
        placement: ImportPlacement,
    ) -> Result<(), String> {
        let mut world = blank_world();
        let mut staging = new_document(&mut world);
        staging.next_object_id = self.next_object_id;
        staging.object_counter = self.object_counter;
        staging.next_mesh_id = self.next_mesh_id;
        staging.view.clone_from(&self.view);
        install(&mut world, staging.prepare()?)?;
        let existing = self.objects.iter().filter_map(|o| o.occupied());
        crate::import::import_now(&mut world, path, placement, existing)?;
        let mut added = capture(&mut world)?.0;
        if !self.textures.is_empty() && !added.textures.is_empty() {
            for object in &mut added.objects {
                Arc::make_mut(object)
                    .material
                    .offset_textures(self.textures.len())?;
            }
        }
        if placement == ImportPlacement::Arrange {
            self.view = added.view;
        }
        if self.mesh_brush.is_none() && added.objects.iter().any(|o| o.paintable.is_some()) {
            self.mesh_brush = added.mesh_brush;
        }
        self.next_object_id = added.next_object_id;
        self.next_mesh_id = self.next_mesh_id.max(added.next_mesh_id);
        self.object_counter = added.object_counter;
        self.textures.extend(added.textures);
        self.objects.extend(added.objects);
        Ok(())
    }
}
