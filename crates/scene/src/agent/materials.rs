//! Edits of texture references and selection of objects for model export.
use super::*;
use std::collections::HashMap;

impl ProjectDocument {
    pub(super) fn edit_map(
        &mut self,
        id: &str,
        slot: TextureSlot,
        path: Option<&Path>,
        repeat: bool,
        source_space: Option<pentimento_color::SourceSpace>,
    ) -> Result<(), String> {
        let i = self.index_of(id)?;
        let object = Arc::make_mut(&mut self.objects[i]);
        if object.canvas.is_some()
            || object
                .projection
                .as_ref()
                .is_some_and(|p| !p.layers.is_empty())
        {
            return Err("Choose a mesh without a live projection".into());
        }
        if path.is_some() && !object.has_coordinates() {
            return Err("Use prepare_paint to create UV0 before attaching a texture".into());
        }
        if source_space.is_some() && (path.is_none() || !slot.is_color()) {
            return Err(
                "Assign a source space only when loading a base color or emissive texture".into(),
            );
        }
        let map = path
            .map(|path| slot.load(path, repeat, source_space))
            .transpose()?;
        if let Some(image) = &map {
            if slot == TextureSlot::BaseColor
                && let Some((_, StorageDocument::Uv(w, h))) = object.paintable
                && image.dimensions() != (w, h)
            {
                return Err(format!(
                    "Use a {w} × {h} base color map to match this object's paint"
                ));
            }
            if slot == TextureSlot::Normal
                && let Some(mesh) = &mut object.mesh
            {
                let mut rendered = (**mesh).clone().restore();
                if !rendered.contains_attribute(Mesh::ATTRIBUTE_TANGENT) {
                    rendered
                        .generate_tangents()
                        .map_err(|e| format!("Cannot orient the normal map. {e}"))?;
                    *mesh = Arc::new(MeshDocument::capture(&rendered)?);
                }
            }
        }
        object.material.replace_map(&mut self.textures, slot, map)
    }

    pub(super) fn export_model(
        &self,
        path: PathBuf,
        replace: Vec<PathBuf>,
        ids: Option<Vec<String>>,
        own_geometry: bool,
    ) -> Result<Outcome, Failure> {
        let invalid = |message| Failure::new(Code::InvalidRequest, message);
        let mut world = self
            .output_with_geometry(own_geometry)
            .map_err(Failure::file)?;
        let selected = if let Some(ids) = ids {
            if ids.is_empty() {
                return Err(invalid(
                    "Supply mesh IDs or omit ids to export the visible scene".into(),
                ));
            }
            let mut available: HashMap<_, _> = world
                .query_filtered::<(Entity, &ProjectObjectId), Without<crate::CanvasPlane>>()
                .iter(&world)
                .map(|(e, object)| (object.0.to_string(), e))
                .collect();
            let entities = ids
                .into_iter()
                .map(|id| {
                    available.remove(&id).ok_or_else(|| {
                        invalid(format!(
                            "Choose each mesh once. ID {id} is repeated or unavailable"
                        ))
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            Some(entities)
        } else {
            None
        };
        let files = crate::export::write_model(&mut world, &path, replace, selected, own_geometry)
            .map_err(Failure::publication)?;
        Ok(Outcome::Written { path, files })
    }
}
