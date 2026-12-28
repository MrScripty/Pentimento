//! Prepare one paint receiver using the editor's UV layout and texture transfer.
//! Only that object's geometry and material enter the temporary asset store.
use super::*;
use crate::sculpt_mode::SculptSurface;
use painting::poly_mesh::document::Polygons;

impl ProjectDocument {
    /// A new layer stack or canvas receiver must have coordinates. Keep the
    /// caller's existing UV addressing unless they explicitly ask to separate it.
    pub(super) fn ensure_uvs(&mut self, key: &str, size: [u32; 2]) -> Result<(), String> {
        if !self.objects[self.index_of(key)?].has_coordinates() {
            self.prepare_paint(key, size)?;
        }
        Ok(())
    }

    pub(super) fn prepare_paint(&mut self, key: &str, size: [u32; 2]) -> Result<(), String> {
        let i = self.index_of(key)?;
        let o = Arc::make_mut(&mut self.objects[i]);
        if o.canvas.is_some() || o.projection.as_ref().is_some_and(|p| !p.layers.is_empty()) {
            return Err("Choose a mesh without a saved live projection".into());
        }
        if o.paintable.is_none() {
            let target = (size[0], size[1]);
            crate::graphics_limits::texture(target, painting::MAX_CANVAS_SIZE)?;
            let texels = u64::from(size[0]) * u64::from(size[1]);
            painting::memory::room_for(texels.saturating_mul(96)).map_err(|e| e.to_string())?;
            o.lay_out(&mut self.textures, target)?;
        }
        let stack = o.stack(Some(size))?;
        self.save_stack(key, &stack)
    }
}

impl ObjectDocument {
    // Render vertices can carry placeholder zeroes for geometry whose authoring
    // data has no UVs. In that case a fresh paint receiver needs a real layout.
    pub(super) fn has_coordinates(&self) -> bool {
        if let Some(SurfaceDocument(surface)) = &self.surface {
            return surface
                .chunks
                .values()
                .any(|chunk| chunk.mesh.uvs().is_some());
        }
        self.polygons
            .as_ref()
            .map_or_else(|| self.has_uv0(), Polygons::has_uvs)
    }

    fn lay_out(
        &mut self,
        textures: &mut Vec<ImageDocument>,
        size: (u32, u32),
    ) -> Result<(), String> {
        let mut world = blank_world();
        let mesh = self.triangles()?.restore();
        let polygons = self
            .polygons
            .as_ref()
            .map(|p| crate::ModelPolygons::restore(p, &mesh))
            .transpose()?;
        let sculpt = self
            .surface
            .as_ref()
            .map(|s| SculptSurface::new(s.0.clone(), &mesh));
        let handle = world.resource_mut::<Assets<Mesh>>().add(mesh);
        let original = handle.id();
        let mut object = world.spawn(Mesh3d(handle));
        if let Some(sculpt) = sculpt {
            object.insert(sculpt);
        }
        if let Some(polygons) = polygons {
            object.insert(polygons);
        }
        if let Some(animation) = &self.animation {
            object.insert((**animation).clone());
        }
        let id = object.id();
        let material = self
            .material
            .local_material(textures, &mut world.resource_mut::<Assets<Image>>())?;
        let (_, redrawn) =
            crate::uv_layout::separate_textured(&mut world, id, &material, size, Some(size))?;
        let handle = &world
            .get::<Mesh3d>(id)
            .ok_or("Missing mesh after UV layout")?
            .0;
        if handle.id() != original {
            let mesh = world
                .resource::<Assets<Mesh>>()
                .get(handle)
                .ok_or("Missing UV layout")?;
            if let Some(sculpt) = world.get::<SculptSurface>(id) {
                let sculpt = sculpt
                    .current(mesh)
                    .ok_or("The new UVs do not match the sculpt levels")?;
                self.surface = Some(SurfaceDocument(sculpt.clone()));
            } else {
                self.mesh = Some(Arc::new(MeshDocument::capture(mesh)?));
                if let Some(polygons) = world.get::<crate::ModelPolygons>(id) {
                    let current = polygons
                        .current(mesh)
                        .ok_or("The new UVs do not match the original polygons")?;
                    self.polygons = Some(Polygons::Mesh(current.clone()));
                }
                if let Some(animation) = world.get::<crate::animation::Animation>(id) {
                    self.animation = Some(Arc::new(animation.clone()));
                }
            }
        }
        if let Some(material) = redrawn {
            self.material = MaterialDocument::capture_local(
                &material,
                world.resource::<Assets<Image>>(),
                textures,
            )?;
        }
        if self
            .material
            .color_image(textures)
            .is_some_and(|image| image.dimensions() != size)
        {
            self.material.resize_color(textures, size)?;
        }
        Ok(())
    }
}
