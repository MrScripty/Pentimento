//! Reconstruct a complete project for offline output without a running editor.
use super::*;

pub(crate) fn from_file(
    path: &Path,
    clips: &std::collections::BTreeMap<u64, String>,
    seconds: f32,
) -> Result<World, String> {
    let (mut document, _) = read_document(path)?;
    if !clips.is_empty() {
        // Validate the original mesh and rig before sampling the detached pose.
        document.validate()?;
        let mut pending = clips.clone();
        for object in &mut document.objects {
            if let Some(clip) = pending.remove(&object.id) {
                Arc::make_mut(object).pose(Some(crate::animation::Cursor { clip, seconds }))?;
            }
        }
        if let Some(id) = pending.keys().next() {
            return Err(format!("Unknown animation target {id}"));
        }
    }
    document.output_world()
}

pub(super) fn blank_world() -> World {
    let mut world = World::new();
    world.init_resource::<ProjectState>();
    world.init_resource::<Assets<Mesh>>();
    world.init_resource::<Assets<Image>>();
    world.init_resource::<Assets<StandardMaterial>>();
    world.init_resource::<crate::SceneLighting>();
    world.init_resource::<crate::SceneAmbientOcclusion>();
    world.init_resource::<crate::look::SceneLook>();
    world.spawn((
        crate::MainCamera,
        crate::OrbitCamera::default(),
        Transform::default(),
    ));
    world
}

impl ProjectDocument {
    pub(super) fn output_world(&self) -> Result<World, String> {
        self.output_with_geometry(false)
    }

    pub(super) fn output_with_geometry(&self, own_geometry: bool) -> Result<World, String> {
        let prepared = self.clone().prepare()?;
        #[cfg(feature = "mesh_painting")]
        let prepared = surfaces::evaluate_recipes(prepared)?;
        let mut world = blank_world();
        install(&mut world, prepared)?;
        crate::projection_painting::restore_appearance(&mut world)?;
        #[cfg(feature = "mesh_painting")]
        surfaces::upload(&mut world, own_geometry)?;
        #[cfg(not(feature = "mesh_painting"))]
        let _ = own_geometry;
        Ok(world)
    }
}

#[cfg(feature = "mesh_painting")]
pub(super) mod surfaces {
    use super::*;
    use crate::painted_height::Displaced;
    use bevy::ecs::system::RunSystemOnce;
    use painting::{
        HeightMap, SurfaceAtlas,
        procedural::{Placement, SurfaceInputs},
        uv_layers::UvLayers,
    };
    use pentimento_ipc::PaintedHeightView;
    use std::sync::atomic::AtomicBool;

    impl ObjectDocument {
        pub(in crate::project) fn placement(&self, id: u32, sun: Vec3) -> Placement {
            Placement {
                origin: self.translation.into(),
                linear: Mat3::from_quat(Quat::from_array(self.rotation))
                    * Mat3::from_diagonal(self.scale.into()),
                sun,
                object: id,
            }
        }
    }

    pub(super) fn evaluate_recipes(
        mut prepared: PreparedProject,
    ) -> Result<PreparedProject, String> {
        let sky = prepared.document.lighting.clone().unwrap_or_default();
        let sun = *crate::lighting::daylight(&sky).back();
        for object in &mut prepared.objects {
            let doc = &mut object.document;
            let Some(layers) = doc.uv_layers.as_ref() else {
                continue;
            };
            if !layers.layers.iter().any(|l| l.live.is_some()) {
                continue;
            }
            let id = doc
                .paintable
                .as_ref()
                .ok_or("A surface recipe needs a paintable object")?
                .0;
            let placement = doc.placement(id, sun);
            let mut stack = UvLayers::restore((**layers).clone())?;
            crate::rest_shape::at_rest(doc.animation.as_deref(), &object.mesh)
                .and_then(|mesh| evaluate(&mut stack, &mesh, placement, &AtomicBool::new(false)))
                .map_err(|reason| {
                    format!("Cannot evaluate paint on object {}. {reason}", doc.id)
                })?;
            doc.uv_layers = Some(Arc::new(stack.document().clone()));
        }

        Ok(prepared)
    }
    pub(super) fn upload(world: &mut World, own_geometry: bool) -> Result<(), String> {
        world.init_resource::<crate::surface_cache::SurfaceCache>();
        world.init_resource::<crate::surface_shading::Abilities>();
        world.init_resource::<crate::surface_shading::MadeShading>();
        world
            .run_system_once(crate::material_paint::upload_painted_material)
            .map_err(|e| e.to_string())?;
        if !own_geometry {
            prepare_height(world)?;
        }
        world
            .run_system_once(crate::surface_shading::show_shading)
            .map_err(|e| e.to_string())?;

        Ok(())
    }
    fn evaluate(
        stack: &mut UvLayers,
        mesh: &Mesh,
        placement: Placement,
        signal: &AtomicBool,
    ) -> Result<(), String> {
        let atlas = atlas(stack, mesh)?;
        let inputs = SurfaceInputs::of_atlas(&atlas, placement);
        stack.evaluate_live(&inputs, signal)
    }

    pub(in crate::project) fn atlas(stack: &UvLayers, mesh: &Mesh) -> Result<SurfaceAtlas, String> {
        let (width, height) = (stack.document().width, stack.document().height);
        painting::memory::room_for(u64::from(width) * u64::from(height) * 64)
            .map_err(|e| format!("Cannot prepare this surface in the available memory. {e}"))?;
        let surface =
            crate::surface_cache::build(mesh).ok_or("The mesh needs texture coordinates")?;
        SurfaceAtlas::new(surface, width, height)
            .ok_or_else(|| "Cannot construct the surface atlas for this mesh".into())
    }
    /// In a live editor the surface cache may take several frames to prepare a
    /// large mesh. A render in a detached world has no later frame to wait for.
    fn prepare_height(world: &mut World) -> Result<(), String> {
        let mut query = world.query::<(
            Entity,
            &crate::PaintableMesh,
            &Mesh3d,
            &MeshMaterial3d<StandardMaterial>,
        )>();
        let painting = world.resource::<crate::MeshPaintingResource>();
        let objects: Vec<_> = query
            .iter(world)
            .filter_map(|(entity, paint, mesh, material)| {
                let settings = crate::painted_height::settings(world, entity);
                let layers = painting.uv_layers(paint.mesh_id)?.document();
                if settings.view == PaintedHeightView::Hidden || !layers.has_height() {
                    return None;
                }
                Some((
                    entity,
                    paint.mesh_id,
                    mesh.0.id(),
                    material.0.clone(),
                    settings,
                    (layers.width, layers.height),
                ))
            })
            .collect();
        if objects.is_empty() {
            return Ok(());
        }
        world.resource_scope(
            |world, mut cache: Mut<crate::surface_cache::SurfaceCache>| -> Result<(), String> {
                let meshes = world.resource_ref::<Assets<Mesh>>();
                for (_, _, mesh, _, _, size) in &objects {
                    let texels = u64::from(size.0) * u64::from(size.1);
                    painting::memory::room_for(texels.saturating_mul(64))
                        .map_err(|e| e.to_string())?;
                    cache
                        .atlas(&meshes, *mesh, *size)
                        .ok_or("Cannot prepare the painted surface for rendering")?;
                }
                Ok(())
            },
        )?;
        world
            .run_system_once(crate::painted_relief::upload_painted_relief)
            .map_err(|e| e.to_string())?;
        for (entity, id, mesh, material, settings, _) in objects {
            let painted = world
            .get::<crate::painted_relief::PaintedRelief>(entity)
            .filter(|p| p.bound)
            .ok_or(
                "Cannot prepare the paint's relief. Check the object's normals and texture layout.",
            )?;
            if settings.view == PaintedHeightView::Displaced {
                let mesh = world
                    .resource::<Assets<Mesh>>()
                    .get(mesh)
                    .ok_or("Missing painted mesh")?;
                let layers = world
                    .resource::<crate::MeshPaintingResource>()
                    .uv_layers(id)
                    .ok_or("Missing painted layers")?;
                let map = Arc::new(HeightMap::of(layers.document(), None, None));
                let moved =
                    Displaced::for_output(painted.relief.clone(), mesh, material, settings, map)?;
                world.entity_mut(entity).insert(moved);
            }
        }
        Ok(())
    }
}
