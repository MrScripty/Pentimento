//! The material an object has of its own, below its paint.
//!
//! Paint shows itself through the same material: it replaces the colour texture and
//! takes over roughness and metalness. What the object had is kept beside the paint,
//! so changes go there and the paint is laid over it anew.

use crate::waves::Waves;
use bevy::prelude::*;
use pentimento_ipc::{ObjectMaterial, Optics};

#[cfg(feature = "mesh_painting")]
use crate::surface_shading::{OwnSurface, ShownShading};
#[cfg(feature = "mesh_painting")]
use painting::shading::Property;

/// Brightest light an object gives off, relative to white on the screen.
const MOST_STRENGTH: f32 = 1000.0;

/// The values a user changes, and how the object is drawn with them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OwnMaterial {
    pub values: ObjectMaterial,
    /// The nodes that make it, if the user built it of some.
    #[cfg(feature = "mesh_painting")]
    pub surface: Option<OwnSurface>,
    alpha: AlphaMode,
    culled: Option<bevy::render::render_resource::Face>,
}

fn unit(value: f32) -> bool {
    (0.0..=1.0).contains(&value)
}

/// Check values from the interface or a file.
pub(crate) fn validate(material: &ObjectMaterial) -> Result<(), String> {
    let m = material;
    let units = [
        m.opacity,
        m.metallic,
        m.roughness,
        m.reflectance,
        m.clearcoat,
        m.clearcoat_roughness,
    ];
    let valid = units
        .iter()
        .chain(&m.color)
        .chain(&m.emissive)
        .all(|v| unit(*v))
        && (0.0..=MOST_STRENGTH).contains(&m.emissive_strength)
        && m.optics.is_valid();
    valid
        .then_some(())
        .ok_or("These material values are not possible.".into())
}

/// The object's material without paint.
pub(crate) fn unpainted(world: &World, entity: Entity) -> Option<StandardMaterial> {
    let handle = &world.get::<MeshMaterial3d<StandardMaterial>>(entity)?.0;
    let materials = world.get_resource::<Assets<StandardMaterial>>()?;
    #[cfg(feature = "mesh_painting")]
    if let Some(original) = projected(world, entity) {
        let mut material = materials.get(&original)?.clone();
        if let Some(shown) = world.get::<ShownShading>(entity) {
            shown.unpainted(&mut material);
        }
        return Some(material);
    }
    #[cfg_attr(not(feature = "mesh_painting"), expect(unused_mut))]
    let mut material = materials.get(handle)?.clone();
    #[cfg(feature = "mesh_painting")]
    {
        if let Some(texture) = world.get::<crate::MeshPaintTexture>(entity) {
            material.base_color = texture.original_color_source;
            material.base_color_texture = texture.original_texture.clone();
        }
        crate::material_paint::unpainted(world, entity, &mut material);
    }
    Some(material)
}

/// The original material of an object that shows paint projected from a canvas.
#[cfg(feature = "mesh_painting")]
fn projected(world: &World, entity: Entity) -> Option<Handle<StandardMaterial>> {
    let targets = world.get_resource::<crate::ProjectionTargets>()?;
    let shown = targets.displays(entity);
    shown.then(|| targets.painted_over(entity).map(|(handle, _)| handle))?
}

pub(crate) fn read(world: &World, entity: Entity) -> Option<OwnMaterial> {
    let from = unpainted(world, entity)?;
    let waves = Waves::of_object(world, entity);
    #[allow(unused_mut)]
    let mut own = OwnMaterial::from_standard(&from).with_waves(waves);
    #[cfg(feature = "mesh_painting")]
    {
        own.surface = world.get(entity).cloned();
    }
    Some(own)
}

impl OwnMaterial {
    pub(crate) fn from_standard(from: &StandardMaterial) -> Self {
        let color = from.base_color.to_srgba();
        let light = from.emissive;
        // The colour is as bright as it can be, and the strength does the rest.
        let strength = light.red.max(light.green).max(light.blue).max(0.0);
        let glow = match strength > 0.0 {
            true => Srgba::from(LinearRgba {
                alpha: 1.0,
                ..light / strength
            }),
            false => Srgba::WHITE,
        };
        let unit = |v: f32| v.clamp(0.0, 1.0);
        OwnMaterial {
            values: ObjectMaterial {
                color: [color.red, color.green, color.blue].map(unit),
                opacity: unit(color.alpha),
                metallic: unit(from.metallic),
                roughness: unit(from.perceptual_roughness),
                reflectance: unit(from.reflectance),
                emissive: [glow.red, glow.green, glow.blue].map(unit),
                emissive_strength: strength.min(MOST_STRENGTH),
                clearcoat: unit(from.clearcoat),
                clearcoat_roughness: unit(from.clearcoat_perceptual_roughness),
                double_sided: from.double_sided,
                optics: Optics {
                    stretch: unit(from.anisotropy_strength),
                    stretch_angle: from.anisotropy_rotation.to_degrees(),
                    ior: from.ior.clamp(1.0, Optics::MOST_IOR),
                    ..Optics::default()
                },
            },
            #[cfg(feature = "mesh_painting")]
            surface: None,
            alpha: from.alpha_mode,
            culled: from.cull_mode,
        }
    }

    pub fn with_waves(mut self, waves: Waves) -> Self {
        let optics = &mut self.values.optics;
        (optics.film, optics.film_ior) = (waves.film, waves.film_ior);
        optics.dispersion = waves.dispersion;
        (optics.smoke, optics.hair) = (waves.smoke, waves.hair);
        self
    }

    /// These values on the object, drawn as they need it.
    #[cfg_attr(not(feature = "mesh_painting"), expect(unused_mut))]
    pub fn with(&self, mut values: ObjectMaterial) -> Self {
        let mut next = self.clone();
        #[cfg(feature = "mesh_painting")]
        if self.surface.is_some() {
            // Its nodes decide about these.
            let own = &self.values;
            values.color = own.color;
            values.roughness = own.roughness;
            values.metallic = own.metallic;
            values.reflectance = own.reflectance;
        }
        if values.opacity < 1.0 && self.alpha == AlphaMode::Opaque {
            next.alpha = AlphaMode::Blend;
        } else if values.opacity == 1.0 && self.values.opacity < 1.0 {
            // A texture with holes has had another mode from the start.
            next.alpha = AlphaMode::Opaque;
        }
        if values.double_sided != self.values.double_sided {
            next.culled = match values.double_sided {
                true => None,
                false => StandardMaterial::default().cull_mode,
            };
        }
        next.values = values;
        next
    }

    /// Made of these nodes, or without any but with the values as they are.
    #[cfg(feature = "mesh_painting")]
    pub fn with_surface(&self, graph: Option<&serde_json::Value>) -> Result<Self, String> {
        let Some(graph) = graph else {
            return Ok(Self {
                surface: None,
                ..self.clone()
            });
        };
        let (surface, look) = OwnSurface::read(graph)?;
        let mut values = self.values.clone();
        if let Some([r, g, b]) = look.color {
            let color = Srgba::from(LinearRgba::rgb(r, g, b));
            values.color = [color.red, color.green, color.blue].map(|v| v.clamp(0.0, 1.0));
        }
        values.roughness = look
            .roughness
            .map_or(values.roughness, |v| v.clamp(0.0, 1.0));
        values.metallic = look.metallic.map_or(values.metallic, |v| v.clamp(0.0, 1.0));
        if look.shading.is_some() {
            let reflections = surface.shades[Property::Reflections as usize];
            values.reflectance = reflections.clamp(0.0, 1.0);
        }
        Ok(Self {
            values,
            surface: Some(surface),
            ..self.clone()
        })
    }

    fn color(&self) -> Color {
        let [r, g, b] = self.values.color;
        Color::srgba(r, g, b, self.values.opacity)
    }

    /// Everything that paint does not take over. `reflectance` is what the object shows
    /// instead of its own.
    fn apply(&self, to: &mut StandardMaterial, reflectance: Option<f32>) {
        let v = &self.values;
        let [r, g, b] = v.emissive;
        let glow = LinearRgba::from(Srgba::rgb(r, g, b)) * v.emissive_strength;
        to.emissive = LinearRgba { alpha: 1.0, ..glow };
        to.reflectance = reflectance.unwrap_or(v.reflectance);
        to.clearcoat = v.clearcoat;
        to.clearcoat_perceptual_roughness = v.clearcoat_roughness;
        to.double_sided = v.double_sided;
        to.anisotropy_strength = v.optics.stretch;
        to.anisotropy_rotation = v.optics.stretch_angle.to_radians();
        to.ior = v.optics.ior;
        to.cull_mode = self.culled;
        to.alpha_mode = self.alpha;
    }

    pub(crate) fn apply_all(&self, to: &mut StandardMaterial, reflectance: Option<f32>) {
        self.apply(to, reflectance);
        to.base_color = self.color();
        to.metallic = self.values.metallic;
        to.perceptual_roughness = self.values.roughness;
    }
}

/// Give an object this material. Objects that share one are separated first.
pub(crate) fn write(world: &mut World, entity: Entity, next: &OwnMaterial) -> Result<(), String> {
    validate(&next.values)?;
    write_standard(world, entity, next)?;
    Waves::of(&next.values.optics).give(&mut world.entity_mut(entity));
    Ok(())
}

fn write_standard(world: &mut World, entity: Entity, next: &OwnMaterial) -> Result<(), String> {
    let missing = "This object has no material that can be changed.";
    let handle = own_handle(world, entity).ok_or(missing)?;
    #[cfg(not(feature = "mesh_painting"))]
    let shown = None;
    #[cfg(feature = "mesh_painting")]
    let before = read(world, entity).ok_or(missing)?.values;
    #[cfg(feature = "mesh_painting")]
    {
        if let Some(original) = projected(world, entity) {
            let v = &next.values;
            let painted = (
                before.color,
                before.opacity,
                before.metallic,
                before.roughness,
            ) != (v.color, v.opacity, v.metallic, v.roughness);
            if painted {
                return Err(
                    "Paint from a canvas covers this object's material. Paint on the \
                            object itself first, which turns that paint into layers."
                        .into(),
                );
            }
            let shown = write_surface(world, entity, next);
            let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
            if let Some(mut material) = materials.get_mut(&original) {
                next.apply(&mut material, shown);
            }
            if let Some(mut material) = materials.get_mut(&handle) {
                next.apply(&mut material, shown);
            }
            return Ok(());
        }
    }
    #[cfg(feature = "mesh_painting")]
    let shown = write_surface(world, entity, next);
    #[cfg(feature = "mesh_painting")]
    {
        if let Some(mut texture) = world.get_mut::<crate::MeshPaintTexture>(entity) {
            let color = next.color();
            let covered = texture.has_paint;
            if texture.original_color_source != color {
                texture.original_color_source = color;
                texture.original_base_color = color.to_linear().to_f32_array();
                texture.needs_full_upload = true;
            }
            let mut bound = false;
            let v = &next.values;
            if let Some(mut painted) =
                world.get_mut::<crate::material_paint::PaintedMaterial>(entity)
            {
                bound = painted.bound;
                painted.set_original(v.roughness, v.metallic);
            }
            if bound && (before.roughness, before.metallic) != (v.roughness, v.metallic) {
                let texture = world.get_mut::<crate::MeshPaintTexture>(entity);
                texture.expect("read above").needs_full_upload = true;
            }
            let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
            let mut material = materials.get_mut(&handle).ok_or(missing)?;
            next.apply(&mut material, shown);
            if !covered {
                material.base_color = color;
            }
            if !bound {
                material.metallic = v.metallic;
                material.perceptual_roughness = v.roughness;
            }
            return Ok(());
        }
    }
    let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
    next.apply_all(&mut *materials.get_mut(&handle).ok_or(missing)?, shown);
    Ok(())
}

/// Give an object the nodes of its material. Returns the strength of reflections that it
/// shows until its shading is laid over it anew.
#[cfg(feature = "mesh_painting")]
fn write_surface(world: &mut World, entity: Entity, next: &OwnMaterial) -> Option<f32> {
    let mut object = world.entity_mut(entity);
    match &next.surface {
        Some(surface) if object.get() != Some(surface) => {
            object.insert(surface.clone());
        }
        Some(_) => {}
        None => {
            object.remove::<OwnSurface>();
        }
    }
    let mut shown = object.get_mut::<ShownShading>()?;
    Some(shown.set_reflectance(next.values.reflectance))
}

/// The material asset of an object, which no other object uses.
fn own_handle(world: &mut World, entity: Entity) -> Option<Handle<StandardMaterial>> {
    let handle = world
        .get::<MeshMaterial3d<StandardMaterial>>(entity)?
        .0
        .clone();
    let shared = world
        .query::<(Entity, &MeshMaterial3d<StandardMaterial>)>()
        .iter(world)
        .any(|(other, m)| other != entity && m.0 == handle);
    if !shared {
        return Some(handle);
    }
    let mut materials = world.get_resource_mut::<Assets<StandardMaterial>>()?;
    let copy = materials.get(&handle)?.clone();
    let own = materials.add(copy);
    world.entity_mut(entity).insert(MeshMaterial3d(own.clone()));
    Some(own)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(world: &mut World, material: StandardMaterial) -> Entity {
        world.init_resource::<Assets<StandardMaterial>>();
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(material);
        world.spawn(MeshMaterial3d(material)).id()
    }

    #[test]
    fn values_come_back_as_they_were_set() {
        let mut world = World::new();
        let entity = object(&mut world, StandardMaterial::default());
        let before = read(&world, entity).unwrap();
        let values = ObjectMaterial {
            color: [0.5, 0.25, 1.0],
            opacity: 0.5,
            metallic: 0.75,
            roughness: 0.2,
            reflectance: 0.9,
            emissive: [1.0, 0.5, 0.0],
            emissive_strength: 4.0,
            clearcoat: 0.3,
            clearcoat_roughness: 0.1,
            double_sided: true,
            optics: Default::default(),
        };
        write(&mut world, entity, &before.with(values.clone())).unwrap();
        let after = read(&world, entity).unwrap();
        let close = |a: f32, b: f32| (a - b).abs() < 1.0e-4;
        assert!(
            after
                .values
                .emissive
                .iter()
                .zip(values.emissive)
                .all(|(a, b)| close(*a, b))
        );
        assert!(close(after.values.emissive_strength, 4.0));
        assert_eq!(after.values.color, values.color);
        assert_eq!(after.alpha, AlphaMode::Blend);
        assert_eq!(after.culled, None);
        write(&mut world, entity, &before).unwrap();
        let again = read(&world, entity).unwrap();
        assert_eq!(again.alpha, before.alpha);
        assert_eq!(again.culled, before.culled);
        assert_eq!(again.values.metallic, before.values.metallic);
        let mut wrong = values;
        wrong.roughness = f32::NAN;
        assert!(write(&mut world, entity, &before.with(wrong)).is_err());
    }

    #[test]
    fn an_object_that_shares_its_material_gets_its_own() {
        let mut world = World::new();
        let first = object(&mut world, StandardMaterial::default());
        let handle = world
            .get::<MeshMaterial3d<StandardMaterial>>(first)
            .unwrap();
        let second = world.spawn(MeshMaterial3d(handle.0.clone())).id();
        let before = read(&world, first).unwrap();
        let mut values = before.values.clone();
        values.metallic = 1.0;
        write(&mut world, second, &before.with(values)).unwrap();
        assert_eq!(read(&world, first).unwrap(), before);
        assert_eq!(read(&world, second).unwrap().values.metallic, 1.0);
    }
}
