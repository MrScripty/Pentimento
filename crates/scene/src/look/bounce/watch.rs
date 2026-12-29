//! Invalidate only when a source of indirect light changes. Neither camera
//! motion nor the last bake's texture is part of the integrator input.
use super::{live::Preview, *};
use crate::look::{SceneLight, SceneLook};
use bevy::ecs::{entity::EntityHashMap, system::SystemParam};
use pentimento_ipc::{LightingSettings, Surroundings};
use std::{collections::HashSet, sync::Arc};

#[derive(PartialEq)]
struct Object {
    mesh: AssetId<Mesh>,
    material: AssetId<StandardMaterial>,
    place: Transform,
}

#[derive(Default, PartialEq)]
pub(super) struct Inputs {
    pub(super) settings: BounceSettings,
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

#[derive(SystemParam)]
pub(super) struct Changes<'w, 's> {
    look: Res<'w, SceneLook>,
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
    fn collect(&mut self, next: &mut Inputs) -> bool {
        let mut changed_data = false;
        next.settings = self.look.bounce;
        next.surroundings = self.look.surroundings.clone();
        next.panorama = self.look.panorama.as_ref().map(|p| Arc::as_ptr(p) as usize);
        next.sky = self
            .sky
            .as_ref()
            .map(|s| s.settings.clone())
            .unwrap_or_default();
        next.lamps.clear();
        for (entity, light, place) in &self.lights {
            changed_data |= light.is_changed();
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
        changed_data
    }
}

#[derive(Debug, PartialEq, Eq, Default)]
pub(super) enum Change {
    #[default]
    None,
    Strength,
    Rebuild,
}

impl Inputs {
    fn difference(&mut self, next: &Inputs, assets_changed: bool) -> Change {
        let strength = self.settings.strength;
        // The previous inputs are scratch storage after the swap below.
        self.settings.strength = next.settings.strength;
        if assets_changed || self != next {
            Change::Rebuild
        } else if strength != next.settings.strength {
            Change::Strength
        } else {
            Change::None
        }
    }
}

pub(super) fn observe(mut changes: Changes, mut preview: ResMut<Preview>, mut next: Local<Inputs>) {
    if !changes.look.bounce.enabled {
        preview.change = Change::None;
        if preview.inputs.settings.enabled {
            preview.change = Change::Rebuild;
            preview.inputs = Inputs::default();
            *next = Inputs::default();
        }
        return;
    }
    let assets_changed = changes.collect(&mut next);
    preview.change = preview.inputs.difference(&next, assets_changed);
    std::mem::swap(&mut preview.inputs, &mut next);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuse_requires_identical_sources_and_sampling() {
        let mut inputs = Inputs::default();
        let mut next = Inputs::default();
        assert_eq!(inputs.difference(&next, false), Change::None);
        next.settings.strength = 0.5;
        assert_eq!(inputs.difference(&next, false), Change::Strength);
        next.settings.strength = 0.;
        assert_eq!(inputs.difference(&next, true), Change::Rebuild);
        next.settings.strength = 3.;
        next.settings.seed ^= 1;
        assert_eq!(inputs.difference(&next, false), Change::Rebuild);
        next.settings.seed ^= 1;
        next.settings.resolution += 2;
        assert_eq!(inputs.difference(&next, false), Change::Rebuild);
    }
}
