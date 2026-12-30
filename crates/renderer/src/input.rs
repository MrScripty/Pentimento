//! Owned, scene-linear Rec.709 inputs. Distances are in metres.
use glam::{Affine2, Affine3A, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Scene {
    pub meshes: Vec<Mesh>,
    pub materials: Vec<Material>,
    pub textures: Vec<Texture>,
}

/// Per-vertex attributes may be omitted. Triangles index all attributes together.
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mesh {
    pub id: u64,
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    pub material: usize,
    /// Column-major linear transform followed by translation.
    pub transform: Affine3A,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    /// Row-major, tightly packed RGBA8. Alpha is always linear.
    pub rgba: Vec<u8>,
    /// Alternative straight, signed, linear ACEScg pixels for color slots.
    /// Supply exactly one buffer. Data maps always use the byte buffer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub acescg: Vec<[f32; 4]>,
    /// Decode RGB before filtering only when bound to base color or emission.
    pub srgb: bool,
    pub repeats: bool,
}

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlphaMode {
    #[default]
    Opaque,
    Mask(f32),
    Blend,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Material {
    pub base_color: [f32; 4],
    pub emission: [f32; 3],
    pub dielectric_f0: [f32; 3],
    pub metallic: f32,
    pub roughness: f32,
    pub transmission: f32,
    pub coat: f32,
    pub coat_roughness: f32,
    pub finish_coat: f32,
    pub glow: f32,
    pub sheen: f32,
    pub ior: f32,
    pub unlit: bool,
    pub double_sided: bool,
    pub flip_normal_map_y: bool,
    pub uv_transform: Affine2,
    pub alpha_mode: AlphaMode,
    pub base_texture: Option<usize>,
    pub normal_texture: Option<usize>,
    /// Roughness in green, metallic in blue.
    pub surface_texture: Option<usize>,
    pub occlusion_texture: Option<usize>,
    pub emission_texture: Option<usize>,
    /// Alpha modulates dielectric reflectance strength before squaring for F0.
    pub reflectance_texture: Option<usize>,
    /// Overrides transmission, finish_coat, glow and sheen respectively.
    pub finish_texture: Option<usize>,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            base_color: [1.; 4],
            emission: [0.; 3],
            dielectric_f0: [0.04; 3],
            metallic: 0.,
            roughness: 0.5,
            transmission: 0.,
            coat: 0.,
            coat_roughness: 0.12,
            finish_coat: 0.,
            glow: 0.,
            sheen: 0.,
            ior: 1.5,
            unlit: false,
            double_sided: false,
            flip_normal_map_y: false,
            uv_transform: Affine2::IDENTITY,
            alpha_mode: AlphaMode::Opaque,
            base_texture: None,
            normal_texture: None,
            surface_texture: None,
            occlusion_texture: None,
            emission_texture: None,
            reflectance_texture: None,
            finish_texture: None,
        }
    }
}

fn nonnegative(value: f32) -> bool {
    value.is_finite() && value >= 0.
}

impl Scene {
    /// Check geometry, attributes, transforms, texture storage and references before tracing.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_materials()?;
        self.validate_meshes()
    }

    fn validate_materials(&self) -> Result<(), String> {
        for (i, t) in self.textures.iter().enumerate() {
            let count = (t.width as usize).checked_mul(t.height as usize);
            let valid = if t.acescg.is_empty() {
                !t.rgba.is_empty() && count.and_then(|n| n.checked_mul(4)) == Some(t.rgba.len())
            } else {
                t.rgba.is_empty()
                    && !t.srgb
                    && count == Some(t.acescg.len())
                    && t.acescg
                        .iter()
                        .all(|p| p.iter().all(|v| v.is_finite()) && (0. ..=1.).contains(&p[3]))
            };
            if !valid {
                return Err(format!(
                    "Texture {i} requires one complete RGBA8 or linear ACEScg buffer and valid dimensions"
                ));
            }
        }
        for (i, m) in self.materials.iter().enumerate() {
            let mask = if let AlphaMode::Mask(a) = m.alpha_mode {
                a
            } else {
                0.
            };
            let weights = [
                mask,
                m.base_color[3],
                m.metallic,
                m.roughness,
                m.transmission,
                m.coat,
                m.coat_roughness,
                m.finish_coat,
                m.glow,
                m.sheen,
            ];
            if !m.uv_transform.is_finite()
                || !m.ior.is_finite()
                || m.ior < 1.
                || !m.base_color.into_iter().chain(m.emission).all(nonnegative)
                || !weights
                    .into_iter()
                    .chain(m.dielectric_f0)
                    .all(|w| (0.0..=1.).contains(&w))
            {
                return Err(format!(
                    "Invalid color, weight, UV transform or IOR in material {i}"
                ));
            }
            if [
                m.base_texture,
                m.normal_texture,
                m.surface_texture,
                m.occlusion_texture,
                m.emission_texture,
                m.reflectance_texture,
                m.finish_texture,
            ]
            .into_iter()
            .flatten()
            .any(|id| id >= self.textures.len())
            {
                return Err(format!("Missing texture in material {i}"));
            }
            if [
                m.normal_texture,
                m.surface_texture,
                m.occlusion_texture,
                m.finish_texture,
                m.reflectance_texture,
            ]
            .into_iter()
            .flatten()
            .any(|id| !self.textures[id].acescg.is_empty())
            {
                return Err(format!(
                    "Material {i} uses an ACEScg color texture as a data map"
                ));
            }
        }
        Ok(())
    }

    fn validate_meshes(&self) -> Result<(), String> {
        if self.meshes.len() >= u32::MAX as usize {
            return Err("Too many meshes for the scene index".into());
        }
        let mut ids = HashSet::new();
        for mesh in &self.meshes {
            let id = mesh.id;
            if !ids.insert(id) {
                return Err(format!("Duplicate mesh ID {id}"));
            }
            if mesh.material >= self.materials.len() {
                return Err(format!("Missing material on mesh {id}"));
            }
            let n = mesh.positions.len();
            if n >= u32::MAX as usize
                || mesh.indices.is_empty()
                || !mesh.indices.len().is_multiple_of(3)
                || mesh.indices.len() / 3 >= u32::MAX as usize
                || mesh.indices.iter().any(|&v| v as usize >= n)
            {
                return Err(format!("Invalid triangle indices on mesh {id}"));
            }
            if [mesh.normals.len(), mesh.uvs.len(), mesh.colors.len()]
                .into_iter()
                .any(|len| len != 0 && len != n)
            {
                return Err(format!("Attribute lengths differ on mesh {id}"));
            }
            let det = mesh.transform.matrix3.determinant();
            if !mesh.transform.is_finite()
                || !det.is_finite()
                || det == 0.
                || !mesh.transform.inverse().is_finite()
                || !mesh
                    .positions
                    .iter()
                    .all(|&p| mesh.transform.transform_point3(Vec3::from(p)).is_finite())
                || !mesh.uvs.iter().all(|&uv| {
                    self.materials[mesh.material]
                        .uv_transform
                        .transform_point2(Vec2::from(uv))
                        .is_finite()
                })
                || !mesh
                    .normals
                    .iter()
                    .flatten()
                    .chain(mesh.colors.iter().flatten())
                    .all(|v| v.is_finite())
            {
                return Err(format!(
                    "Invalid transform or non-finite vertex data on mesh {id}"
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LightSample {
    pub direction: Vec3,
    pub distance: f32,
    pub irradiance: Vec3,
    pub shadows: bool,
}

/// Supplies Rec.709 linear radiance and explicit light samples in world space.
pub trait Lighting: Send + Sync {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
    fn light_count(&self) -> usize;
    fn sample(&self, index: usize, at: Vec3, jitter: Vec2) -> Option<LightSample>;
    fn environment(&self, dir: Vec3, primary: bool, jitter: Vec2) -> Vec3;
    /// Return RGB transmittance and additive in-scattered radiance, in that order.
    fn through_medium(&self, dir: Vec3, distance: f32) -> (Vec3, Vec3);
    /// Scene-white radiance scale for unlit surfaces and MaterialX emission.
    fn unit(&self) -> f32;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Lights {
    pub environment: [f32; 3],
    pub sources: Vec<Light>,
}
impl Default for Lights {
    fn default() -> Self {
        Self {
            environment: [1.; 3],
            sources: Vec::new(),
        }
    }
}
fn shadows_enabled() -> bool {
    true
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Light {
    /// Intensity is total isotropic power.
    Point {
        position: [f32; 3],
        color: [f32; 3],
        intensity: f32,
        #[serde(default = "shadows_enabled")]
        shadows: bool,
    },
    /// Direction points towards the source. Intensity is normal irradiance.
    Directional {
        direction: [f32; 3],
        color: [f32; 3],
        intensity: f32,
        #[serde(default = "shadows_enabled")]
        shadows: bool,
    },
}
impl Lights {
    pub fn validate(&self) -> Result<(), String> {
        if !self.environment.into_iter().all(nonnegative) {
            return Err("Invalid environment color".into());
        }
        for (i, &light) in self.sources.iter().enumerate() {
            let (valid, color, intensity) = match light {
                Light::Point {
                    position,
                    color,
                    intensity,
                    ..
                } => (Vec3::from(position).is_finite(), color, intensity),
                Light::Directional {
                    direction,
                    color,
                    intensity,
                    ..
                } => (
                    Vec3::from(direction).try_normalize().is_some(),
                    color,
                    intensity,
                ),
            };
            if !valid
                || !color.into_iter().all(nonnegative)
                || !nonnegative(intensity)
                || !(Vec3::from(color) * intensity).is_finite()
            {
                return Err(format!("Invalid light {i}"));
            }
        }
        Ok(())
    }
}
impl Lighting for Lights {
    fn validate(&self) -> Result<(), String> {
        Lights::validate(self)
    }
    fn light_count(&self) -> usize {
        self.sources.len()
    }
    fn sample(&self, index: usize, at: Vec3, _: Vec2) -> Option<LightSample> {
        Some(match *self.sources.get(index)? {
            Light::Point {
                position,
                color,
                intensity,
                shadows,
            } => {
                let delta = Vec3::from(position) - at;
                LightSample {
                    direction: delta.try_normalize()?,
                    distance: delta.length(),
                    irradiance: Vec3::from(color)
                        * (intensity
                            / (4. * std::f32::consts::PI * delta.length_squared().max(1e-10))),
                    shadows,
                }
            }
            Light::Directional {
                direction,
                color,
                intensity,
                shadows,
            } => LightSample {
                direction: Vec3::from(direction).try_normalize()?,
                distance: f32::INFINITY,
                irradiance: Vec3::from(color) * intensity,
                shadows,
            },
        })
    }
    fn environment(&self, _: Vec3, _: bool, _: Vec2) -> Vec3 {
        self.environment.into()
    }
    fn through_medium(&self, _: Vec3, _: f32) -> (Vec3, Vec3) {
        (Vec3::ONE, Vec3::ZERO)
    }
    fn unit(&self) -> f32 {
        1.
    }
}
impl Texture {
    pub(crate) fn sample(&self, uv: Vec2, color: bool) -> Vec4 {
        let at = if self.repeats {
            uv - uv.floor()
        } else {
            uv.clamp(Vec2::ZERO, Vec2::ONE)
        };
        let pixel = at * Vec2::new(self.width as f32, self.height as f32) - 0.5;
        let base = pixel.floor().as_i64vec2();
        let weight = pixel - pixel.floor();
        let index = |i: i64, n: u32| {
            if self.repeats {
                i.rem_euclid(n as i64) as usize
            } else {
                i.clamp(0, n as i64 - 1) as usize
            }
        };
        let read = |x, y| {
            let texel = index(y, self.height) * self.width as usize + index(x, self.width);
            if !self.acescg.is_empty() {
                return Vec4::from_array(self.acescg[texel]);
            }
            let i = 4 * texel;
            let value = Vec4::from_array(std::array::from_fn(|c| self.rgba[i + c] as f32 / 255.));
            if color && self.srgb {
                value
                    .truncate()
                    .map(crate::color::srgb_to_linear)
                    .extend(value.w)
            } else {
                value
            }
        };
        let row = |y| read(base.x, y).lerp(read(base.x + 1, y), weight.x);
        row(base.y).lerp(row(base.y + 1), weight.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle() -> Scene {
        Scene {
            meshes: vec![Mesh {
                id: 7,
                positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
                indices: vec![0, 1, 2],
                ..Default::default()
            }],
            materials: vec![Material::default()],
            ..Default::default()
        }
    }

    #[test]
    fn mesh_validation_accepts_omissions_and_rejects_malformed_data() {
        let scene = triangle();
        scene.validate().unwrap();
        let mut duplicate = scene.clone();
        duplicate.meshes.push(scene.meshes[0].clone());
        assert!(duplicate.validate().is_err());
        let invalid = |change: fn(&mut Mesh)| {
            let mut copy = scene.clone();
            change(&mut copy.meshes[0]);
            assert!(copy.validate().is_err());
        };
        invalid(|m| m.normals.push([0.; 3]));
        invalid(|m| m.uvs.push([0.; 2]));
        invalid(|m| m.colors.push([1.; 4]));
        invalid(|m| m.positions[1][1] = f32::NAN);
        invalid(|m| m.indices[1] = 3);
        invalid(|m| m.indices.push(2));
        invalid(|m| m.material = 1);
        invalid(|m| m.transform = Affine3A::ZERO);
    }

    #[test]
    fn checked_texture_sizes_and_material_references() {
        let mut scene = triangle();
        scene.materials[0].normal_texture = Some(0);
        assert!(scene.validate().is_err());
        scene.textures.push(Texture {
            width: u32::MAX,
            height: u32::MAX,
            rgba: vec![0; 4],
            ..Default::default()
        });
        assert!(scene.validate().is_err());
        scene.textures[0].width = 1;
        scene.textures[0].height = 1;
        scene.validate().unwrap();
        scene.materials[0].roughness = f32::NAN;
        assert!(scene.validate().is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn wire_defaults_and_unknown_fields() {
        let raw = r#"{"meshes":[{"positions":[[0,0,0],[1,0,0],[0,1,0]],"indices":[0,1,2]}],"materials":[{}]}"#;
        let scene: Scene = serde_json::from_str(raw).unwrap();
        scene.validate().unwrap();
        assert_eq!(scene.meshes[0].transform, Affine3A::IDENTITY);
        assert_eq!(scene.materials[0].base_color, [1.; 4]);
        assert!(serde_json::from_str::<Scene>(&raw.replace("positions", "position")).is_err());
        assert!(serde_json::from_str::<Lights>(r#"{"sources":[{"kind":"point","color":[1,1,1],"intensity":2,"position":[0,1,0],"shadow":false}]}"#).is_err());
    }

    #[test]
    fn light_directions_and_inverse_square_falloff() {
        let mut lights = Lights {
            sources: vec![
                Light::Point {
                    position: [0.; 3],
                    color: [1.; 3],
                    intensity: 4. * std::f32::consts::PI,
                    shadows: true,
                },
                Light::Directional {
                    direction: [0., 2., 0.],
                    color: [1.; 3],
                    intensity: 1.,
                    shadows: false,
                },
            ],
            ..Default::default()
        };
        lights.validate().unwrap();
        let sample = lights.sample(0, Vec3::Z * 2., Vec2::ZERO).unwrap();
        assert_eq!(sample.direction, -Vec3::Z);
        assert_eq!(sample.distance, 2.);
        assert_eq!(sample.irradiance, Vec3::splat(0.25));
        assert!(lights.sample(0, Vec3::ZERO, Vec2::ZERO).is_none());
        let sun = lights.sample(1, Vec3::X, Vec2::ZERO).unwrap();
        assert_eq!(sun.direction, Vec3::Y);
        assert!(sun.distance.is_infinite());
        if let Light::Directional { direction, .. } = &mut lights.sources[1] {
            *direction = [0.; 3];
        }
        assert!(lights.validate().is_err());
    }
}
