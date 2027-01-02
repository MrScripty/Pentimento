//! Owned, scene-linear Rec.709 inputs. Distances are in metres.
use glam::{Affine2, Affine3A, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
mod area;
pub mod table;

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
    /// Where the mesh is later while the shutter is open, evenly spread. The last one is
    /// when it closes, and each vertex goes straight from one to the next. Empty for a mesh
    /// at rest.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub moves: Vec<Move>,
    /// The ID of another mesh whose vertices, faces and density this one has too. It brings
    /// none of its own. However many copies there are, the shape takes memory once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<u64>,
    /// Hair, fur or grass in place of faces. The positions are then the points of the strands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strands: Option<Strands>,
    /// How dense the fog of its material is from place to place. Even without it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub density: Option<Density>,
}

/// Threads that are much thinner than a pixel, each from its root to its tip. They go
/// straight from point to point and are shaded as if they were smooth.
#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Strands {
    /// How many points each strand has, at least two. Together they are all vertices.
    pub points: Vec<u32>,
    /// One for each point, or one for all.
    pub radii: Vec<f32>,
}

/// How strands scatter light. The base color is that of a thick bundle, and the roughness
/// is that along a strand.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Hair {
    /// Roughness around a strand, 0 to 1. Rougher strands spread light to the sides.
    pub around: f32,
    /// How far the scales on a strand stand out towards its tip, in radians.
    pub tilt: f32,
}

impl Default for Hair {
    fn default() -> Self {
        Self {
            around: 0.3,
            tilt: 0.035,
        }
    }
}

/// Values at the centers of cells that fill the box around a mesh before it is placed.
#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Density {
    /// Along X, Y and Z, in which order the values are.
    pub size: [u32; 3],
    /// One leaves the numbers of the [`Fog`] as they are.
    pub values: Vec<f32>,
}

impl Density {
    /// The highest value.
    pub fn peak(&self) -> f32 {
        self.values.iter().copied().fold(0., f32::max)
    }

    fn validate(&self) -> Result<(), String> {
        let count = self.size.iter().try_fold(1usize, |n, &side| {
            let side = (1..=1024).contains(&side).then_some(side as usize)?;
            n.checked_mul(side)
        });
        if count != Some(self.values.len()) {
            return Err("needs 1 to 1024 cells along each side, and a value for each".into());
        }
        let sound = |v: &f32| v.is_finite() && *v >= 0.;
        if !self.values.iter().all(sound) {
            return Err("must be finite and not negative".into());
        }
        Ok(())
    }
}

/// What light meets inside a closed, convex mesh that does not show itself, per metre.
#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Fog {
    pub absorption: [f32; 3],
    pub scattering: [f32; 3],
    /// Light that each metre adds. One is as bright as a white surface without shading.
    pub emission: [f32; 3],
    /// From -1, back where it came from, to 1, straight on.
    pub anisotropy: f32,
}

impl Fog {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn medium(&self, space: crate::ColorSpace) -> crate::volume::Medium {
        // The color of what is scattered belongs to Rec.709. The same light is lost.
        let scattering = Vec3::from(self.scattering);
        let all = scattering + Vec3::from(self.absorption);
        let scattering = (space.from_rec709() * scattering).clamp(Vec3::ZERO, all);
        crate::volume::Medium {
            absorption: all - scattering,
            scattering,
            emission: space.from_rec709() * Vec3::from(self.emission),
            anisotropy: self.anisotropy,
        }
    }
}

/// A mesh at a later moment.
#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Move {
    pub transform: Affine3A,
    /// As many as the mesh has, or none if only the transform changes.
    pub positions: Vec<[f32; 3]>,
    /// Given if both the mesh has normals and the positions change.
    pub normals: Vec<[f32; 3]>,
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

/// Subsurface diffusion and thin-sheet transmission. Uniform values are straight.
/// Texture colors and distances are weighted by their corresponding amount so that
/// linear filtering preserves them at the edge of a painted region.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Body {
    /// Multiplies dielectric reflectance before squaring for F0.
    pub reflections: f32,
    pub scatter: f32,
    /// Per-channel scattering distances in metres.
    pub reach: [f32; 3],
    /// Fraction of scattering directed through the surface.
    pub glow: f32,
    pub through: f32,
    pub far_color: [f32; 3],
    /// Overrides reflections, scatter, scatter * glow and through.
    pub amounts_texture: Option<usize>,
    /// RGB stores scatter * reach divided by the supplied distance in metres.
    pub reach_texture: Option<(usize, f32)>,
    /// RGB stores through * far_color.
    pub far_color_texture: Option<usize>,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            reflections: 1.,
            scatter: 0.,
            reach: [0.; 3],
            glow: 0.,
            through: 0.,
            far_color: [0.; 3],
            amounts_texture: None,
            reach_texture: None,
            far_color_texture: None,
        }
    }
}

impl Body {
    /// Recover straight values from a paint compositor or filtered texels.
    pub fn from_premultiplied(
        [reflections, scatter, glow, through]: [f32; 4],
        reach: Vec3,
        far_color: Vec3,
    ) -> Self {
        Self {
            reflections,
            scatter,
            reach: (reach / scatter.max(1e-3)).to_array(),
            glow: (glow / scatter.max(1e-3)).min(1.),
            through,
            far_color: (far_color / through.max(1e-3)).min(Vec3::ONE).to_array(),
            ..Default::default()
        }
    }

    /// Resolve painted maps with a raw data sampler. Without UVs use uniform values.
    pub fn sample(self, data: impl Fn(Option<usize>) -> Option<Vec4>) -> Self {
        let Some(amounts) = data(self.amounts_texture) else {
            return self;
        };
        let reach = self
            .reach_texture
            .and_then(|(id, scale)| data(Some(id)).map(|pixel| pixel.truncate() * scale));
        let far_color = data(self.far_color_texture).map(Vec4::truncate);
        Self::from_premultiplied(
            amounts.to_array(),
            reach.unwrap_or(Vec3::ZERO),
            far_color.unwrap_or(Vec3::ZERO),
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Material {
    /// Fills the mesh with fog in place of its surface.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog: Option<Fog>,
    pub base_color: [f32; 4],
    pub emission: [f32; 3],
    /// Zero compensates for camera exposure. One uses physical scene radiance.
    pub emissive_exposure_weight: f32,
    pub dielectric_f0: [f32; 3],
    pub body: Body,
    pub metallic: f32,
    pub roughness: f32,
    pub transmission: f32,
    pub coat: f32,
    pub coat_roughness: f32,
    pub finish_coat: f32,
    pub glow: f32,
    pub sheen: f32,
    pub ior: f32,
    /// How much longer the highlight is along the surface, as in glTF. It follows the first
    /// texture coordinate, or the horizontal without coordinates.
    pub anisotropy: f32,
    /// Turns that direction, in radians.
    pub anisotropy_rotation: f32,
    /// A clear film on top, in nanometres. Zero for none.
    pub film_thickness: f32,
    pub film_ior: f32,
    /// How far glass spreads the colors: 20 divided by the Abbe number, as in glTF.
    pub dispersion: f32,
    /// Only for strands.
    pub hair: Hair,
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
            fog: None,
            base_color: [1.; 4],
            emission: [0.; 3],
            emissive_exposure_weight: 1.,
            dielectric_f0: [0.04; 3],
            body: Body::default(),
            metallic: 0.,
            roughness: 0.5,
            transmission: 0.,
            coat: 0.,
            coat_roughness: 0.12,
            finish_coat: 0.,
            glow: 0.,
            sheen: 0.,
            ior: 1.5,
            anisotropy: 0.,
            anisotropy_rotation: 0.,
            film_thickness: 0.,
            film_ior: 1.3,
            dispersion: 0.,
            hair: Hair::default(),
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

/// In nanometres. Thicker films show no color.
pub const THICKEST_FILM: f32 = 5000.;
/// Twice that of the densest flint glass.
pub const MOST_DISPERSION: f32 = 2.;

fn nonnegative(value: f32) -> bool {
    value.is_finite() && value >= 0.
}

/// Check values and references of materials.
pub(crate) fn validate_materials(
    materials: &[Material],
    textures: &[Texture],
) -> Result<(), String> {
    for (i, m) in materials.iter().enumerate() {
        let mask = if let AlphaMode::Mask(a) = m.alpha_mode {
            a
        } else {
            0.
        };
        let weights = [
            mask,
            m.base_color[3],
            m.emissive_exposure_weight,
            m.body.reflections,
            m.body.scatter,
            m.body.glow,
            m.body.through,
            m.metallic,
            m.roughness,
            m.transmission,
            m.coat,
            m.coat_roughness,
            m.finish_coat,
            m.glow,
            m.sheen,
            m.anisotropy,
        ];
        if !m.uv_transform.is_finite()
            || !m.ior.is_finite()
            || m.ior < 1.
            || !m.anisotropy_rotation.is_finite()
            || !(0. ..=THICKEST_FILM).contains(&m.film_thickness)
            || !(1. ..=3.).contains(&m.film_ior)
            || !(0. ..=MOST_DISPERSION).contains(&m.dispersion)
            || !m
                .base_color
                .into_iter()
                .chain(m.emission)
                .all(f32::is_finite)
            || !m.body.reach.into_iter().all(nonnegative)
            || m.body
                .reach_texture
                .is_some_and(|(_, scale)| !nonnegative(scale))
            || (m.body.amounts_texture.is_none()
                && (m.body.reach_texture.is_some() || m.body.far_color_texture.is_some()))
            || !weights
                .into_iter()
                .chain(m.dielectric_f0)
                .chain(m.body.far_color)
                .all(|w| (0.0..=1.).contains(&w))
        {
            return Err(format!(
                "Invalid color, weight, UV transform or IOR in material {i}"
            ));
        }
        let maps = [
            m.normal_texture,
            m.surface_texture,
            m.occlusion_texture,
            m.reflectance_texture,
            m.finish_texture,
            m.body.amounts_texture,
            m.body.reach_texture.map(|(index, _)| index),
            m.body.far_color_texture,
        ];
        if maps
            .into_iter()
            .chain([m.base_texture, m.emission_texture])
            .flatten()
            .any(|id| id >= textures.len())
        {
            return Err(format!("Missing texture in material {i}"));
        }
        if maps
            .into_iter()
            .flatten()
            .any(|id| !textures[id].acescg.is_empty())
        {
            return Err(format!(
                "Material {i} uses an ACEScg color texture as a data map"
            ));
        }
    }
    Ok(())
}

impl Strands {
    fn validate(&self, mesh: &Mesh) -> Result<(), String> {
        let count = mesh.positions.len();
        let sum = self.points.iter().map(|&n| n as usize).sum::<usize>();
        if self.points.iter().any(|&n| n < 2) || sum != count || count == 0 {
            return Err("need two points each, and all vertices".into());
        }
        if self.radii.len() != 1 && self.radii.len() != count {
            return Err("need one radius or one for each point".into());
        }
        let valid = |r: &f32| r.is_finite() && *r >= 0.;
        if !self.radii.iter().all(valid) || self.radii.iter().all(|r| *r == 0.) {
            return Err("need radii above zero".into());
        }
        if !mesh.normals.is_empty() || mesh.density.is_some() {
            return Err("have no normals and no density".into());
        }
        Ok(())
    }
}

impl Mesh {
    /// The corners of the box around its vertices, and around its texture coordinates.
    fn corners(&self) -> (Vec<[f32; 3]>, Vec<[f32; 2]>) {
        fn of<const N: usize>(all: &[[f32; N]]) -> Vec<[f32; N]> {
            let Some(&first) = all.first() else {
                return Vec::new();
            };
            let (mut low, mut high) = (first, first);
            for value in all {
                for i in 0..N {
                    low[i] = low[i].min(value[i]);
                    high[i] = high[i].max(value[i]);
                }
            }
            let corner = |bits: usize| {
                std::array::from_fn(|i| if bits >> i & 1 == 0 { low[i] } else { high[i] })
            };
            (0..1 << N).map(corner).collect()
        }
        (of(&self.positions), of(&self.uvs))
    }

    /// The mesh that this is a copy of, if that is possible.
    fn copies<'a>(&self, of: Option<&'a Mesh>) -> Result<&'a Mesh, String> {
        let id = self.id;
        let of = of.ok_or_else(|| format!("Mesh {id} copies a mesh that isn't there"))?;
        let own = self.positions.len()
            + self.normals.len()
            + self.uvs.len()
            + self.colors.len()
            + self.indices.len();
        if own > 0 || self.density.is_some() || self.strands.is_some() {
            return Err(format!(
                "Mesh {id} is a copy and can't have a shape of its own"
            ));
        }
        if !self.moves.is_empty() || !of.moves.is_empty() {
            return Err(format!("Mesh {id} is a copy and can't move in a picture"));
        }
        Ok(of)
    }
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
        validate_materials(&self.materials, &self.textures)
    }

    fn validate_meshes(&self) -> Result<(), String> {
        if self.meshes.len() >= u32::MAX as usize {
            return Err("Too many meshes for the scene index".into());
        }
        let mut ids = HashSet::new();
        let sources = self.meshes.iter().filter(|m| m.copy_of.is_none());
        let sources: HashMap<u64, &Mesh> = sources.map(|m| (m.id, m)).collect();
        // Places and coordinates are between these corners, for copies to check only those.
        let mut boxes = HashMap::new();
        for mesh in &self.meshes {
            let id = mesh.id;
            let shape = match mesh.copy_of {
                Some(of) => mesh.copies(sources.get(&of).copied())?,
                None => mesh,
            };
            if !ids.insert(id) {
                return Err(format!("Duplicate mesh ID {id}"));
            }
            if mesh.material >= self.materials.len() {
                return Err(format!("Missing material on mesh {id}"));
            }
            let n = shape.positions.len();
            if n >= u32::MAX as usize
                || shape.indices.is_empty() != shape.strands.is_some()
                || !shape.indices.len().is_multiple_of(3)
                || shape.indices.len() / 3 >= u32::MAX as usize
                || mesh.indices.iter().any(|&v| v as usize >= n)
            {
                return Err(format!("Invalid triangle indices on mesh {id}"));
            }
            if [shape.normals.len(), shape.uvs.len(), shape.colors.len()]
                .into_iter()
                .any(|len| len != 0 && len != n)
            {
                return Err(format!("Attribute lengths differ on mesh {id}"));
            }
            if let Some(strands) = &mesh.strands {
                let told = |e| format!("The strands of mesh {id} {e}");
                strands.validate(mesh).map_err(told)?;
            }
            if shape.strands.is_some() && self.materials[mesh.material].fog.is_some() {
                return Err(format!("The strands of mesh {id} can't be filled with fog"));
            }
            let (positions, uvs) = match mesh.copy_of {
                Some(of) => {
                    let (positions, uvs) = boxes.entry(of).or_insert_with(|| shape.corners());
                    (&positions[..], &uvs[..])
                }
                None => (&shape.positions[..], &shape.uvs[..]),
            };
            if let Some(density) = &mesh.density {
                let told = |e| format!("The density of mesh {id} {e}");
                density.validate().map_err(told)?;
            }
            for step in &mesh.moves {
                let count = step.positions.len();
                let normals = step.normals.len();
                let all = step.positions.iter().chain(&step.normals).flatten();
                if (count != 0 && count != n)
                    || normals != if count == 0 { 0 } else { mesh.normals.len() }
                    || !all.copied().all(f32::is_finite)
                    || !step.transform.is_finite()
                    || !step.transform.inverse().is_finite()
                {
                    return Err(format!("Invalid movement of mesh {id}"));
                }
            }
            let det = mesh.transform.matrix3.determinant();
            if !mesh.transform.is_finite()
                || !det.is_finite()
                || det == 0.
                || !mesh.transform.inverse().is_finite()
                || !positions
                    .iter()
                    .all(|&p| mesh.transform.transform_point3(Vec3::from(p)).is_finite())
                || !uvs.iter().all(|&uv| {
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
    /// True for lamps that can be hit along a sampled direction.
    fn is_extended(&self, _index: usize) -> bool {
        false
    }
    fn along(&self, _index: usize, _at: Vec3, _dir: Vec3) -> Option<LightSample> {
        None
    }
    /// Probability density per unit solid angle for an extended light sample.
    fn density(&self, _index: usize, _at: Vec3, _sample: &LightSample) -> f32 {
        0.
    }
    fn environment(&self, dir: Vec3, primary: bool, jitter: Vec2) -> Vec3;
    /// Return RGB transmittance and additive in-scattered radiance, in that order.
    fn through_medium(&self, dir: Vec3, distance: f32) -> (Vec3, Vec3);
    fn medium_segment(&self, dir: Vec3, _before: f32, distance: f32) -> (Vec3, Vec3) {
        self.through_medium(dir, distance)
    }
    /// Premultiplied scene radiance and alpha on the camera segment.
    fn canvas(&self, _origin: Vec3, _dir: Vec3, _distance: f32) -> Vec4 {
        Vec4::ZERO
    }
    /// Scene-white radiance scale for unlit surfaces and MaterialX emission.
    fn unit(&self) -> f32;
    /// Scene radiance giving unit output after exposure.
    fn exposure_unit(&self) -> f32 {
        self.unit()
    }
    /// The same light as plain data, for tracing on the GPU.
    fn table(&self) -> Result<table::LightTable, String> {
        Err("The GPU does not know this kind of lighting. Choose the CPU.".into())
    }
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
    /// Validated shader compiled by the host. The worker accepts documents
    /// separately via materialx_lights and never serializes executable state.
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(skip)]
    MaterialX {
        light: crate::MaterialXLight,
        shadows: bool,
    },
    /// Intensity is total isotropic power.
    Point {
        position: [f32; 3],
        color: [f32; 3],
        intensity: f32,
        #[serde(default = "shadows_enabled")]
        shadows: bool,
    },
    /// Direction points out from the lamp. Angles are half-angles in radians.
    /// Intensity is radiant intensity on the cone axis, in watts per steradian.
    Spot {
        position: [f32; 3],
        direction: [f32; 3],
        inner_angle: f32,
        outer_angle: f32,
        color: [f32; 3],
        intensity: f32,
        #[serde(default = "shadows_enabled")]
        shadows: bool,
    },
    /// One-sided rectangle. The full edge vectors define the emitting normal
    /// via axis_u cross axis_v. Intensity is radiance per unit emitting area.
    Rectangle {
        center: [f32; 3],
        axis_u: [f32; 3],
        axis_v: [f32; 3],
        color: [f32; 3],
        intensity: f32,
        #[serde(default = "shadows_enabled")]
        shadows: bool,
    },
    /// One-sided ellipse with full diameter vectors and constant radiance.
    Disk {
        center: [f32; 3],
        axis_u: [f32; 3],
        axis_v: [f32; 3],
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
                #[cfg(not(target_arch = "wasm32"))]
                Light::MaterialX { .. } => continue,
                Light::Point {
                    position,
                    color,
                    intensity,
                    ..
                } => (Vec3::from(position).is_finite(), color, intensity),
                Light::Rectangle {
                    color, intensity, ..
                }
                | Light::Disk {
                    color, intensity, ..
                } => (light.area().is_some(), color, intensity),
                Light::Spot {
                    position,
                    direction,
                    inner_angle,
                    outer_angle,
                    color,
                    intensity,
                    ..
                } => (
                    Vec3::from(position).is_finite()
                        && Vec3::from(direction).try_normalize().is_some()
                        && inner_angle >= 0.
                        && inner_angle <= outer_angle
                        && outer_angle > 0.
                        && outer_angle <= std::f32::consts::FRAC_PI_2,
                    color,
                    intensity,
                ),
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
    fn sample(&self, index: usize, at: Vec3, jitter: Vec2) -> Option<LightSample> {
        Some(match *self.sources.get(index)? {
            #[cfg(not(target_arch = "wasm32"))]
            Light::MaterialX { light, shadows } => return light.sample(at, shadows),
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
            light @ (Light::Rectangle { .. } | Light::Disk { .. }) => {
                return light.area()?.sample(at, jitter);
            }
            Light::Spot {
                position,
                direction,
                inner_angle,
                outer_angle,
                color,
                intensity,
                shadows,
            } => {
                let delta = Vec3::from(position) - at;
                let toward = delta.try_normalize()?;
                let cosine = -toward.dot(Vec3::from(direction).try_normalize()?);
                let (outer, inner) = (outer_angle.cos(), inner_angle.cos());
                if cosine < outer {
                    return None;
                }
                let weight = if cosine >= inner {
                    1.
                } else {
                    let t = (cosine - outer) / (inner - outer);
                    t * t * (3. - 2. * t)
                };
                LightSample {
                    direction: toward,
                    distance: delta.length(),
                    irradiance: Vec3::from(color)
                        * (intensity * weight / delta.length_squared().max(1e-10)),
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
    fn is_extended(&self, index: usize) -> bool {
        matches!(
            self.sources.get(index),
            Some(Light::Rectangle { .. } | Light::Disk { .. })
        )
    }
    fn along(&self, index: usize, at: Vec3, dir: Vec3) -> Option<LightSample> {
        self.sources.get(index)?.area()?.along(at, dir)
    }
    fn density(&self, index: usize, _at: Vec3, sample: &LightSample) -> f32 {
        self.sources
            .get(index)
            .and_then(|v| v.area())
            .map_or(0., |a| a.density(sample.direction, sample.distance))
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
    fn table(&self) -> Result<table::LightTable, String> {
        self.plain_table()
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

    #[test]
    fn body_data_rejects_missing_or_color_maps_and_invalid_distances() {
        let mut scene = triangle();
        scene.materials[0].body.amounts_texture = Some(0);
        assert!(scene.validate().is_err());
        scene.textures.push(Texture {
            width: 1,
            height: 1,
            acescg: vec![[1.; 4]],
            ..Default::default()
        });
        assert!(scene.validate().is_err());
        scene.textures[0].acescg.clear();
        scene.textures[0].rgba = vec![128, 255, 0, 0];
        scene.materials[0].body.reach_texture = Some((0, f32::NAN));
        assert!(scene.validate().is_err());
        scene.materials[0].body.reach_texture = Some((0, 0.25));
        scene.validate().unwrap();
        scene.materials[0].body.amounts_texture = None;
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
