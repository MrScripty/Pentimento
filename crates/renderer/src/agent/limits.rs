//! Count object arrays before allocating typed records. A short list of
//! empty JSON objects could otherwise expand into a large vector of default
//! materials. Numeric buffers themselves are bounded by the frame size.
use super::{Code, Failure};
use serde::{
    Deserialize, Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::value::RawValue;
use std::fmt;

pub(super) const MESHES: usize = 4096;
pub(super) const MATERIALS: usize = 4096;
pub(super) const TEXTURES: usize = 1024;
pub(super) const LIGHTS: usize = 128;
pub(super) const BINDINGS: usize = 256;
pub(super) const VERTICES: usize = 1_000_000;
pub(super) const TRIANGLES: usize = 500_000;

#[derive(Default)]
struct Count(usize);

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct Records;
        impl<'de> Visitor<'de> for Records {
            type Value = Count;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an array of objects")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Count, A::Error> {
                let mut n = 0usize;
                while let Some(item) = seq.next_element::<&RawValue>()? {
                    if !item.get().starts_with('{') {
                        return Err(A::Error::custom("Expected an object in the array"));
                    }
                    n = n
                        .checked_add(1)
                        .ok_or_else(|| A::Error::custom("Array too large"))?;
                }
                Ok(Count(n))
            }
        }
        de.deserialize_seq(Records)
    }
}

// Serde normally also accepts a positional array for named structs. The
// public protocol requires keyed records so adding a field cannot shift data.
fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(de: D) -> Result<T, D::Error> {
    let raw = <&RawValue>::deserialize(de)?.get();
    if !raw.starts_with('{') {
        return Err(D::Error::custom("Expected an object"));
    }
    serde_json::from_str(raw).map_err(D::Error::custom)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Scene {
    meshes: Count,
    materials: Count,
    textures: Count,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Lights {
    sources: Count,
}

#[derive(Deserialize)]
struct Load {
    #[serde(deserialize_with = "object")]
    scene: Scene,
    #[serde(default, deserialize_with = "object")]
    lights: Lights,
    #[serde(default)]
    materials: Count,
    #[serde(default)]
    images: Count,
}

pub(super) fn load(raw: &str) -> Result<(), Failure> {
    let shape: Load = serde_json::from_str(raw)?;
    if shape.scene.meshes.0 > MESHES
        || shape.scene.materials.0 > MATERIALS
        || shape.scene.textures.0 > TEXTURES
        || shape.lights.sources.0 > LIGHTS
        || shape.materials.0 > BINDINGS
        || shape.images.0 > TEXTURES
    {
        return Err(Failure::limit());
    }
    Ok(())
}

pub(super) fn set_materials(raw: &str) -> Result<(), Failure> {
    #[derive(Deserialize)]
    struct SetMaterials {
        materials: Count,
    }

    let shape: SetMaterials = serde_json::from_str(raw)?;
    if shape.materials.0 > BINDINGS {
        return Err(Failure::limit());
    }
    Ok(())
}

#[derive(Default, Deserialize)]
struct Record {}

#[derive(Default, Deserialize)]
struct Job {
    #[serde(default, rename = "settings", deserialize_with = "object")]
    _settings: Record,
    #[serde(default, rename = "view", deserialize_with = "object")]
    _view: Record,
}

pub(super) fn render(raw: &str) -> Result<(), Failure> {
    #[derive(Deserialize)]
    struct Render {
        #[serde(default, rename = "job", deserialize_with = "object")]
        _job: Job,
    }
    let _: Render = serde_json::from_str(raw)?;
    Ok(())
}

pub(super) fn geometry(scene: &crate::Scene) -> Result<(), Failure> {
    let (vertices, indices) = scene
        .meshes
        .iter()
        .try_fold((0usize, 0usize), |(v, i), mesh| {
            Some((
                v.checked_add(mesh.positions.len())?,
                i.checked_add(mesh.indices.len())?,
            ))
        })
        .ok_or_else(Failure::limit)?;
    if vertices > VERTICES || indices > 3 * TRIANGLES {
        return Err(Failure::limit());
    }
    scene
        .validate()
        .map_err(|e| Failure::new(Code::InvalidScene, e))
}
