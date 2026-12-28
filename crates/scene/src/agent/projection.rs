//! Project visible canvas paint onto editable UV layers, using the same
//! perspective, material culling, coverage and occlusion as a live preview.
use super::*;
use crate::projection_mapping::{
    ProjectionContext, ProjectionMesh, Receiver, build_mapping, check_room,
};
use crate::surface_cache::{SurfaceCache, visible_sides};
use bevy::mesh::UvChannel;
use painting::uv_layers::UvLayerOp;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(schemars::JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasReceiver {
    pub id: String,
    /// Give dimensions in texels for a new atlas. Existing dimensions are fixed.
    pub size: Option<[u32; 2]>,
    /// Select a layer by ID, or use the current one.
    pub layer: Option<u32>,
}

impl ProjectDocument {
    pub(super) fn clear_projection(
        &mut self,
        id: &str,
        receiver: Option<&str>,
    ) -> Result<(), String> {
        let plane = self.objects[self.index_of(id)?]
            .canvas
            .as_ref()
            .ok_or("Choose a canvas")?
            .plane_id;
        let receiver = receiver.map(|key| self.index_of(key)).transpose()?;
        let mut cleared = false;
        for (index, o) in self.objects.iter_mut().enumerate() {
            if receiver.is_some_and(|i| i != index)
                || !o
                    .projection
                    .as_ref()
                    .is_some_and(|p| p.layers.iter().any(|(k, _)| *k == plane))
            {
                continue;
            }
            let projection = Arc::make_mut(o).projection.as_mut().expect("checked above");
            projection.layers.retain(|(k, _)| *k != plane);
            cleared = true;
        }
        if !cleared {
            return Err("No saved projection for that canvas and receiver".into());
        }
        if self.active_canvas == Some(plane) {
            self.live_projection = false;
        }
        Ok(())
    }

    pub(super) fn project_canvas(
        &mut self,
        id: &str,
        receivers: Vec<CanvasReceiver>,
        signal: &AtomicBool,
    ) -> Result<(), String> {
        if receivers.is_empty() {
            return Err("Choose at least one receiver".into());
        }
        let o = &self.objects[self.index_of(id)?];
        let canvas = o.canvas.as_ref().ok_or("Choose a canvas to project")?;
        let plane_id = canvas.plane_id;
        let camera = canvas
            .camera_position
            .map(Vec3::from_array)
            .unwrap_or_else(|| {
                self.view
                    .as_ref()
                    .map(ViewDocument::restore)
                    .unwrap_or_default()
                    .calculate_position()
            });
        let context = ProjectionContext {
            camera,
            invert_culling: false,
            world_to_canvas: Mat4::from_scale_rotation_translation(
                o.scale.into(),
                Quat::from_array(o.rotation),
                o.translation.into(),
            )
            .inverse(),
            size: Vec2::new(canvas.world_width, canvas.world_height),
            resolution: UVec2::new(canvas.layers.width, canvas.layers.height),
        };
        if !context.world_to_canvas.is_finite() {
            return Err("Invalid canvas transform".into());
        }
        let mut sizes = BTreeMap::new();
        for target in &receivers {
            if let Some(size) = target.size {
                self.ensure_uvs(&target.id, size)?;
            }
            let o = &self.objects[self.index_of(&target.id)?];
            if o.hidden || !o.has_uv0() || o.canvas.is_some() {
                return Err(format!(
                    "Receiver {} must be a visible mesh with UVs",
                    target.id
                ));
            }
            let size = match o.paintable {
                Some((_, StorageDocument::Uv(w, h))) => {
                    if target.size.is_some_and(|s| s != [w, h]) {
                        return Err(format!(
                            "Use the existing {w} × {h} atlas for {}",
                            target.id
                        ));
                    }
                    (w, h)
                }
                Some(_) => return Err(format!("Receiver {} needs a UV atlas", target.id)),
                None => {
                    let [w, h] = target.size.ok_or_else(|| {
                        format!("Supply texture dimensions for receiver {}", target.id)
                    })?;
                    (w, h)
                }
            };
            if sizes.insert(o.id, size).is_some() {
                return Err("Specify each receiver only once".into());
            }
        }
        check_room(context.resolution, sizes.values().copied())?;
        let mut world = self.world()?;
        let (geometry, entities) = projection_scene(&mut world, &sizes, signal)?;
        let mapping = build_mapping(&context, &geometry);
        drop(geometry);
        let source = world
            .resource::<PaintingResource>()
            .get_pipeline(plane_id)
            .ok_or("Missing canvas paint")?
            .layers
            .composited_surface()
            .surface()
            .pixels();
        for target in receivers {
            if signal.load(Ordering::Relaxed) {
                return Err("Projection cancelled".into());
            }
            let o = &self.objects[self.index_of(&target.id)?];
            let entity = *entities.get(&o.id).ok_or("Receiver is unavailable")?;
            let (w, h) = sizes[&o.id];
            let count = u64::from(w) * u64::from(h);
            painting::memory::room_for(count * 96)
                .map_err(|e| format!("Cannot project onto {}. {e}", target.id))?;
            let mut stack = o.stack(Some([w, h]))?;
            if let Some(layer) = target.layer {
                stack.edit(UvLayerOp::Select(layer))?;
            }
            stack.paintable()?;
            let mut pixels = vec![[0.; 4]; count as usize];
            let mut hit = false;
            mapping.all(entity, source, |i, rgba| {
                hit |= rgba[3] > 0.;
                pixels[i as usize] = rgba;
            });
            if !hit {
                return Err(format!(
                    "No visible paint reaches receiver {}. Check occlusion, UVs, face direction and canvas position",
                    target.id
                ));
            }
            stack.project(&pixels)?;
            self.save_stack(&target.id, &stack)?;
        }
        Ok(())
    }
}

type ProjectionScene = (Vec<ProjectionMesh>, BTreeMap<u64, Entity>);

fn projection_scene(
    world: &mut World,
    sizes: &BTreeMap<u64, (u32, u32)>,
    signal: &AtomicBool,
) -> Result<ProjectionScene, String> {
    let mut query = world.query_filtered::<(
        Entity,
        &ProjectObjectId,
        &Mesh3d,
        &GlobalTransform,
        &InheritedVisibility,
        &MeshMaterial3d<StandardMaterial>,
    ), Without<CanvasPlane>>();
    let meshes = world
        .get_resource_ref::<Assets<Mesh>>()
        .ok_or("Mesh assets unavailable")?;
    let materials = world.resource::<Assets<StandardMaterial>>();
    let mut cache = SurfaceCache::default();
    let mut geometry = Vec::new();
    let mut entities = BTreeMap::new();
    for (entity, id, mesh, transform, visible, mat) in query.iter(world) {
        if !visible.get() {
            continue;
        }
        if signal.load(Ordering::Relaxed) {
            return Err("Projection cancelled".into());
        }
        let material = materials.get(&mat.0).ok_or("Missing projection material")?;
        let surface = cache
            .surface(&meshes, mesh.0.id())
            .ok_or_else(|| format!("Cannot read the surface of object {}", id.0))?;
        let receiver = if let Some(&resolution) = sizes.get(&id.0) {
            if material.base_color_channel != UvChannel::Uv0
                || material.uv_transform != bevy::math::Affine2::IDENTITY
            {
                return Err("Projection needs untransformed UV0".into());
            }
            entities.insert(id.0, entity);
            Some(Receiver {
                resolution,
                atlas: cache.atlas(&meshes, mesh.0.id(), resolution),
            })
        } else {
            None
        };
        geometry.push(ProjectionMesh {
            entity,
            receiver,
            surface,
            transform: *transform,
            sides: visible_sides(material.cull_mode, transform),
        });
    }
    Ok((geometry, entities))
}
