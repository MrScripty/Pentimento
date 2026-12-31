//! What changed in the scene since the last look at it, for work that follows the scene
//! without being part of it.
use super::{SceneLight, SceneLook};
use bevy::ecs::{entity::EntityHashMap, system::SystemParam};
use bevy::prelude::*;
use pentimento_ipc::{LightingSettings, Surroundings};
use std::{collections::HashSet, sync::Arc};

#[derive(PartialEq)]
struct Object {
    mesh: AssetId<Mesh>,
    material: AssetId<StandardMaterial>,
    place: Transform,
}

/// The scene as it was at one moment, as far as light depends on it. What assets hold
/// is not compared, see [`Altered`].
#[derive(Default, PartialEq)]
pub(crate) struct Seen {
    surroundings: Surroundings,
    panorama: Option<usize>,
    sky: LightingSettings,
    lamps: EntityHashMap<Transform>,
    objects: EntityHashMap<Object>,
}

type Surface<'a> = (
    Entity,
    &'a Mesh3d,
    &'a MeshMaterial3d<StandardMaterial>,
    &'a Transform,
    Option<&'a Visibility>,
);

/// Whether lights or assets of the scene were written to since the last look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Altered {
    pub lights: bool,
    pub objects: bool,
}

impl Seen {
    pub fn same_objects(&self, other: &Self) -> bool {
        self.objects == other.objects
    }

    pub fn same_light(&self, other: &Self) -> bool {
        self.surroundings == other.surroundings
            && self.panorama == other.panorama
            && self.sky == other.sky
            && self.lamps == other.lamps
    }
}

#[derive(SystemParam)]
pub(crate) struct Changes<'w, 's> {
    pub look: Res<'w, SceneLook>,
    sky: Option<Res<'w, crate::SceneLighting>>,
    lights: Query<'w, 's, (Entity, Ref<'static, SceneLight>, &'static Transform)>,
    objects:
        Query<'w, 's, Surface<'static>, (With<crate::Selectable>, Without<crate::CanvasPlane>)>,
    #[cfg(feature = "sculpting")]
    chunks: Query<'w, 's, &'static Mesh3d, With<crate::sculpt_mode::SculptChunkDisplay>>,
    meshes: MessageReader<'w, 's, AssetEvent<Mesh>>,
    materials: MessageReader<'w, 's, AssetEvent<StandardMaterial>>,
    images: MessageReader<'w, 's, AssetEvent<Image>>,
    painted: Option<Res<'w, crate::painting_system::DirtyTileUploadBuffer>>,
    library: Res<'w, Assets<StandardMaterial>>,
}

fn changed<T: Asset>(event: &AssetEvent<T>) -> Option<AssetId<T>> {
    match event {
        AssetEvent::Modified { id } | AssetEvent::Added { id } | AssetEvent::Removed { id } => {
            Some(*id)
        }
        _ => None,
    }
}

impl Changes<'_, '_> {
    /// Note the scene as it is now in `next`.
    pub fn collect(&mut self, next: &mut Seen) -> Altered {
        let mut changed_data = false;
        let mut lights = false;
        next.surroundings = self.look.surroundings.clone();
        next.panorama = self.look.panorama.as_ref().map(|p| Arc::as_ptr(p) as usize);
        next.sky = self
            .sky
            .as_ref()
            .map(|s| s.settings.clone())
            .unwrap_or_default();
        next.lamps.clear();
        for (entity, light, place) in &self.lights {
            lights |= light.is_changed();
            next.lamps.insert(entity, *place);
        }
        let meshes: HashSet<_> = self.meshes.read().filter_map(changed).collect();
        let materials: HashSet<_> = self.materials.read().filter_map(changed).collect();
        let painted = self
            .painted
            .iter()
            .flat_map(|p| p.canvases.iter().map(|c| c.image_id));
        let images: HashSet<_> = self
            .images
            .read()
            .filter_map(changed)
            .chain(painted)
            .collect();
        #[cfg(feature = "sculpting")]
        if !meshes.is_empty() {
            changed_data |= self.chunks.iter().any(|m| meshes.contains(&m.0.id()));
        }
        next.objects.clear();
        for (entity, mesh, material, place, visibility) in &self.objects {
            if visibility == Some(&Visibility::Hidden) {
                continue;
            }
            let mesh = mesh.0.id();
            let material = material.0.id();
            changed_data |= meshes.contains(&mesh) || materials.contains(&material);
            if !changed_data
                && !images.is_empty()
                && let Some(m) = self.library.get(material)
            {
                changed_data = [
                    &m.base_color_texture,
                    &m.emissive_texture,
                    &m.metallic_roughness_texture,
                    &m.normal_map_texture,
                    &m.occlusion_texture,
                    &m.depth_map,
                ]
                .into_iter()
                .flatten()
                .any(|handle| images.contains(&handle.id()));
            }
            next.objects.insert(
                entity,
                Object {
                    mesh,
                    material,
                    place: *place,
                },
            );
        }
        Altered {
            lights,
            objects: changed_data,
        }
    }
}
