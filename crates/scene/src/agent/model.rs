//! Polygon queries and detached modeling operations. The actual topology
//! changes and UV layout choices are shared with the interactive editor.
use super::*;
use crate::mesh_edit::{ModelPolygons, detached};
pub use detached::{
    ExtrudeAlong, ModelAction, ModelElement, ModelOperation, ModelTool, Polygon as ModelFace,
    PolygonMesh,
};
use painting::poly_mesh::{PolyMesh, document::Polygons};

impl ObjectDocument {
    fn polygon_mesh(&self, mesh: &Mesh) -> Result<PolyMesh, String> {
        if self.canvas.is_some() {
            return Err("Choose a mesh object to model".into());
        }
        if let Some(known) = &self.polygons {
            return known.restore();
        }
        detached::read(mesh)
    }
}

impl ProjectDocument {
    pub(super) fn polygons(&self, id: &str) -> Result<Outcome, String> {
        let o = &self.objects[self.index_of(id)?];
        let polygons = o.polygon_mesh(&o.triangles()?.restore())?;
        Ok(Outcome::Polygons {
            mesh: Box::new(detached::inspect(&polygons)),
        })
    }

    pub(super) fn model(
        &mut self,
        id: &str,
        element: ModelElement,
        indices: Option<Vec<u32>>,
        tool: ModelTool,
    ) -> Result<(), String> {
        let i = self.index_of(id)?;
        let o = Arc::make_mut(&mut self.objects[i]);
        if o.animation.is_some() {
            return Err(crate::animation::DETACH.into());
        }
        let triangles = o
            .mesh
            .take()
            .ok_or("Create a triangle copy of the sculpt before modeling")?;
        if triangles.has_colors() || triangles.has_uv1() {
            return Err(super::PROTECTED.into());
        }
        let mut mesh = Arc::unwrap_or_clone(triangles).restore();
        let polygons = o.polygon_mesh(&mesh)?;
        let transform = Transform {
            translation: o.translation.into(),
            rotation: Quat::from_array(o.rotation),
            scale: o.scale.into(),
        };
        if !transform.rotation.is_normalized()
            || !transform.scale.is_finite()
            || transform.scale.abs().min_element() == 0.
        {
            return Err("A modeling operation needs an invertible object transform".into());
        }
        let size = o.paint_area(&self.textures)?;
        let result = detached::apply(polygons, transform.into(), element, indices, tool, size)?;
        if let Some((size, places)) = size.zip(result.places) {
            o.transfer(&mut self.textures, size, &places)?;
        }
        result.mesh.check().map_err(|e| e.to_string())?;
        ModelPolygons::show(result.mesh.clone(), &mut mesh);
        o.mesh = Some(Arc::new(MeshDocument::capture(&mesh)?));
        o.polygons = Some(Polygons::Mesh(result.mesh));
        Ok(())
    }
}
