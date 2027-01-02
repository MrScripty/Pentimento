//! Meshes, images and materials of a project. Unsupported data is refused, never
//! silently dropped.
use crate::surface_cache::copied;
use crate::waves::Waves;
use bevy::{
    asset::RenderAssetUsages,
    image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    mesh::UvChannel,
    mesh::{Indices, VertexAttributeValues},
    prelude::*,
    render::render_resource::{Extent3d, Face, PrimitiveTopology, TextureDimension, TextureFormat},
};
use pentimento_ipc::Optics;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
#[path = "material_api.rs"]
pub(crate) mod material_api;
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
#[path = "triangles.rs"]
pub(crate) mod triangles;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MeshDocument {
    #[serde(with = "painting::pixel_codec")]
    pub positions: Vec<[f32; 3]>,
    #[serde(default, with = "painting::pixel_codec::optional")]
    pub(crate) normals: Option<Vec<[f32; 3]>>,
    #[serde(default, with = "painting::pixel_codec::optional")]
    uv0: Option<Vec<[f32; 2]>>,
    #[serde(default, with = "painting::pixel_codec::optional")]
    uv1: Option<Vec<[f32; 2]>>,
    #[serde(default, with = "painting::pixel_codec::optional")]
    tangents: Option<Vec<[f32; 4]>>,
    #[serde(default, with = "painting::pixel_codec::optional")]
    colors: Option<Vec<[f32; 4]>>,
    indices: IndexDocument,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum IndexDocument {
    None,
    U16(#[serde(with = "painting::pixel_codec")] Vec<u16>),
    U32(#[serde(with = "painting::pixel_codec")] Vec<u32>),
}
/// The lists of a mesh, wherever they lie.
struct Lists<'a> {
    positions: &'a [[f32; 3]],
    normals: Option<&'a [[f32; 3]]>,
    uv0: Option<&'a [[f32; 2]]>,
    uv1: Option<&'a [[f32; 2]]>,
    tangents: Option<&'a [[f32; 4]]>,
    colors: Option<&'a [[f32; 4]]>,
    indices: IndexList<'a>,
}
enum IndexList<'a> {
    None,
    U16(&'a [u16]),
    U32(&'a [u32]),
}
impl<'a> Lists<'a> {
    fn of(mesh: &'a Mesh) -> Result<Self, String> {
        if mesh.primitive_topology() != PrimitiveTopology::TriangleList
            || mesh.morph_targets().is_some()
        {
            return Err("Project v1 supports triangle meshes without morph targets".into());
        }
        let supported = [
            Mesh::ATTRIBUTE_POSITION.id,
            Mesh::ATTRIBUTE_NORMAL.id,
            Mesh::ATTRIBUTE_UV_0.id,
            Mesh::ATTRIBUTE_UV_1.id,
            Mesh::ATTRIBUTE_TANGENT.id,
            Mesh::ATTRIBUTE_COLOR.id,
        ];
        if mesh.attributes().any(|(a, _)| !supported.contains(&a.id)) {
            return Err("Project v1 does not support this mesh attribute".into());
        }
        let f3 = |a| match mesh.attribute(a) {
            None => Ok(None),
            Some(VertexAttributeValues::Float32x3(v)) => Ok(Some(&v[..])),
            _ => Err("Unsupported mesh attribute format".to_string()),
        };
        let f2 = |a| match mesh.attribute(a) {
            None => Ok(None),
            Some(VertexAttributeValues::Float32x2(v)) => Ok(Some(&v[..])),
            _ => Err("Unsupported mesh attribute format".to_string()),
        };
        let f4 = |a| match mesh.attribute(a) {
            None => Ok(None),
            Some(VertexAttributeValues::Float32x4(v)) => Ok(Some(&v[..])),
            _ => Err("Unsupported mesh attribute format".to_string()),
        };
        Ok(Self {
            positions: f3(Mesh::ATTRIBUTE_POSITION)?.ok_or("Missing mesh positions")?,
            normals: f3(Mesh::ATTRIBUTE_NORMAL)?,
            uv0: f2(Mesh::ATTRIBUTE_UV_0)?,
            uv1: f2(Mesh::ATTRIBUTE_UV_1)?,
            tangents: f4(Mesh::ATTRIBUTE_TANGENT)?,
            colors: f4(Mesh::ATTRIBUTE_COLOR)?,
            indices: match mesh.indices() {
                None => IndexList::None,
                Some(Indices::U16(v)) => IndexList::U16(v),
                Some(Indices::U32(v)) => IndexList::U32(v),
            },
        })
    }
    fn validate(&self) -> Result<(), String> {
        // As many as can be numbered. That they fit into memory is known when they are
        // here.
        self.validate_within(u32::MAX as usize, 3 << 30)
    }
    fn validate_within(&self, max_vertices: usize, max_corners: usize) -> Result<(), String> {
        let n = self.positions.len();
        let lengths = [
            self.normals.map(<[_]>::len),
            self.uv0.map(<[_]>::len),
            self.uv1.map(<[_]>::len),
            self.tangents.map(<[_]>::len),
            self.colors.map(<[_]>::len),
        ];
        fn finite<const N: usize>(values: &[[f32; N]]) -> bool {
            let values = values.par_iter().with_min_len(1 << 14);
            values.all(|v| v.iter().all(|v| v.is_finite()))
        }
        let finite = finite(self.positions)
            && self.normals.is_none_or(finite)
            && self.uv0.is_none_or(finite)
            && self.uv1.is_none_or(finite)
            && self.tangents.is_none_or(finite)
            && self.colors.is_none_or(finite);
        let (count, valid) = match self.indices {
            IndexList::None => (n, true),
            IndexList::U16(v) => (v.len(), v.iter().all(|&i| (i as usize) < n)),
            IndexList::U32(v) => {
                let known = v.par_iter().with_min_len(1 << 14);
                (v.len(), known.all(|&i| (i as usize) < n))
            }
        };
        if n == 0
            || n > max_vertices
            || count > max_corners
            || count == 0
            || count % 3 != 0
            || !valid
            || !finite
            || lengths.into_iter().flatten().any(|v| v != n)
        {
            return Err("Invalid or over-limit project mesh arrays/indices".into());
        }
        Ok(())
    }
}
impl MeshDocument {
    /// Restore moves the arrays unless another revision still owns them.
    pub(crate) fn byte_count(&self) -> u64 {
        fn bytes<T>(values: &Option<Vec<T>>) -> u64 {
            std::mem::size_of_val(values.as_deref().unwrap_or_default()) as u64
        }
        let indices = match &self.indices {
            IndexDocument::None => 0,
            IndexDocument::U16(v) => std::mem::size_of_val(v.as_slice()),
            IndexDocument::U32(v) => std::mem::size_of_val(v.as_slice()),
        };
        std::mem::size_of_val(self.positions.as_slice()) as u64
            + bytes(&self.normals)
            + bytes(&self.uv0)
            + bytes(&self.uv1)
            + bytes(&self.tangents)
            + bytes(&self.colors)
            + indices as u64
    }

    #[cfg(feature = "atmosphere")]
    pub(crate) fn pose(&mut self, animation: &crate::animation::Animation) -> Result<(), String> {
        self.pose_at(animation, animation.cursor.as_ref())
    }
    #[cfg(feature = "atmosphere")]
    pub(crate) fn pose_at(
        &mut self,
        animation: &crate::animation::Animation,
        cursor: Option<&crate::animation::Cursor>,
    ) -> Result<(), String> {
        let next = animation.rig.deform(&animation.bind, cursor)?;
        if next.len() != self.positions.len() {
            return Err("Rig no longer fits this mesh".into());
        }
        self.positions = next;
        self.normals = animation.normals_at(cursor)?;
        if self.normals.is_none() || self.tangents.is_some() {
            let mut mesh = self.clone().restore();
            if self.normals.is_none() {
                mesh.compute_normals();
            }
            if self.tangents.is_some() {
                mesh.generate_tangents()
                    .map_err(|_| "Cannot recompute tangents for this pose")?;
            }
            *self = Self::capture(&mesh)?;
        }
        Ok(())
    }
    #[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
    pub(crate) fn has_colors(&self) -> bool {
        self.colors.is_some()
    }
    #[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
    pub(crate) fn has_uv1(&self) -> bool {
        self.uv1.is_some()
    }
    pub(crate) fn has_uv0(&self) -> bool {
        self.uv0.as_ref().is_some_and(|v| !v.is_empty())
    }
    pub(crate) fn same_sculpt_surface(&self, other: &Self) -> bool {
        // Chunk merge order is a runtime HashMap detail. Compare oriented corner
        // position/UV triangles independently of emitted render vertex order.
        // Normals remain lossless in BOTH representations; they are not geometry.
        fn triangles(m: &MeshDocument) -> Vec<[[u32; 5]; 3]> {
            let indices: Vec<usize> = match &m.indices {
                IndexDocument::None => (0..m.positions.len()).collect(),
                IndexDocument::U16(v) => v.iter().map(|v| *v as usize).collect(),
                IndexDocument::U32(v) => v.iter().map(|v| *v as usize).collect(),
            };
            let mut triangles = Vec::new();
            for ids in indices.chunks_exact(3) {
                let mut t = [[0; 5]; 3];
                for (corner, &id) in ids.iter().enumerate() {
                    let p = m.positions[id];
                    let uv = m.uv0.as_ref().map_or([0.; 2], |v| v[id]);
                    t[corner] = [
                        p[0].to_bits(),
                        p[1].to_bits(),
                        p[2].to_bits(),
                        uv[0].to_bits(),
                        uv[1].to_bits(),
                    ];
                }
                let mut best = t;
                for _ in 0..2 {
                    t.rotate_left(1);
                    best = best.min(t);
                }
                triangles.push(best);
            }
            triangles.sort_unstable();
            triangles
        }
        self.uv1.is_none()
            && self.tangents.is_none()
            && self.colors.is_none()
            && triangles(self) == triangles(other)
    }
    #[cfg(test)]
    pub(crate) fn matches(&self, mesh: &Mesh) -> bool {
        Self::capture(mesh)
            .ok()
            .is_some_and(|rhs| serde_json::to_vec(&rhs).ok() == serde_json::to_vec(self).ok())
    }
    pub fn capture(mesh: &Mesh) -> Result<Self, String> {
        let lists = Lists::of(mesh)?;
        painting::memory::room_for(crate::surface_cache::size(mesh))
            .map_err(|shortage| format!("The project cannot be copied now. {shortage}"))?;
        lists.validate()?;
        Ok(Self {
            positions: copied(lists.positions),
            normals: lists.normals.map(copied),
            uv0: lists.uv0.map(copied),
            uv1: lists.uv1.map(copied),
            tangents: lists.tangents.map(copied),
            colors: lists.colors.map(copied),
            indices: match lists.indices {
                IndexList::None => IndexDocument::None,
                IndexList::U16(v) => IndexDocument::U16(v.to_vec()),
                IndexList::U32(v) => IndexDocument::U32(copied(v)),
            },
        })
    }
    /// Refuse a mesh that [`MeshDocument::capture`] would refuse, without copying it.
    /// Tells whether it has texture coordinates.
    pub fn check(mesh: &Mesh) -> Result<bool, String> {
        let lists = Lists::of(mesh)?;
        lists.validate()?;
        Ok(lists.uv0.is_some_and(|v| !v.is_empty()))
    }
    pub fn validate(&self) -> Result<(), String> {
        self.lists().validate()
    }
    /// Project versions 1 to 3 have lower limits.
    pub fn validate_text(&self) -> Result<(), String> {
        self.lists().validate_within(250_000, 750_000)
    }
    fn lists(&self) -> Lists<'_> {
        Lists {
            positions: &self.positions,
            normals: self.normals.as_deref(),
            uv0: self.uv0.as_deref(),
            uv1: self.uv1.as_deref(),
            tangents: self.tangents.as_deref(),
            colors: self.colors.as_deref(),
            indices: match &self.indices {
                IndexDocument::None => IndexList::None,
                IndexDocument::U16(v) => IndexList::U16(v),
                IndexDocument::U32(v) => IndexList::U32(v),
            },
        }
    }
    pub fn restore(self) -> Mesh {
        let mut m = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        if let Some(v) = self.normals {
            m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, v);
        }
        if let Some(v) = self.uv0 {
            m.insert_attribute(Mesh::ATTRIBUTE_UV_0, v);
        }
        if let Some(v) = self.uv1 {
            m.insert_attribute(Mesh::ATTRIBUTE_UV_1, v);
        }
        if let Some(v) = self.tangents {
            m.insert_attribute(Mesh::ATTRIBUTE_TANGENT, v);
        }
        if let Some(v) = self.colors {
            m.insert_attribute(Mesh::ATTRIBUTE_COLOR, v);
        }
        match self.indices {
            IndexDocument::None => {}
            IndexDocument::U16(v) => m.insert_indices(Indices::U16(v)),
            IndexDocument::U32(v) => m.insert_indices(Indices::U32(v)),
        };
        m
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImageDocument {
    width: u32,
    height: u32,
    format: ImageFormat,
    // Editing and history share immutable texture bytes until an atlas changes.
    #[serde(
        serialize_with = "painting::pixel_codec::serialize",
        deserialize_with = "image_bytes"
    )]
    data: std::sync::Arc<Vec<u8>>,
    /// Whether the texture goes on beyond its border.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    repeats: bool,
}
fn image_bytes<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<std::sync::Arc<Vec<u8>>, D::Error> {
    painting::pixel_codec::deserialize(d).map(std::sync::Arc::new)
}

/// The sampler of textures that repeat.
pub(crate) fn repeating() -> ImageSampler {
    ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        ..ImageSamplerDescriptor::linear()
    })
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
enum ImageFormat {
    Rgba8Srgb,
    Rgba8,
    Bgra8Srgb,
    Bgra8,
    /// Little-endian half floats in extended scene-linear Rec.709.
    Rgba16Linear,
}
impl ImageDocument {
    pub(crate) fn restore_bytes(&self) -> u64 {
        if std::sync::Arc::strong_count(&self.data) > 1 {
            self.byte_count() as u64
        } else {
            0
        }
    }

    pub(crate) fn validate_direct_uv(&self, width: u32, height: u32) -> Result<(), String> {
        Self::check_shared((self.width, self.height), self.format, (width, height))?;
        self.validate()
    }
    fn check_shared(
        size: (u32, u32),
        format: ImageFormat,
        wanted: (u32, u32),
    ) -> Result<(), String> {
        if size != wanted || !matches!(format, ImageFormat::Rgba8Srgb | ImageFormat::Rgba16Linear) {
            return Err("DirectUV requires a same-size sRGB or linear float original image".into());
        }
        Ok(())
    }
    /// Refuse an image that [`ImageDocument::capture`] and
    /// [`ImageDocument::validate_direct_uv`] would refuse, without copying it.
    pub(crate) fn check_direct_uv(image: &Image, width: u32, height: u32) -> Result<(), String> {
        let (format, _) = Self::format_of(image)?;
        let data = image.data.as_ref();
        let data = data.ok_or("Missing CPU-readable project image asset")?;
        let size = (image.width(), image.height());
        Self::check_size(size, format, data.len())?;
        Self::check_shared(size, format, (width, height))
    }
    /// How an image is stored, and whether it repeats.
    fn format_of(image: &Image) -> Result<(ImageFormat, bool), String> {
        let repeats = image.sampler == repeating();
        if image.texture_descriptor.dimension != TextureDimension::D2
            || image.texture_descriptor.size.depth_or_array_layers != 1
            || image.texture_descriptor.mip_level_count != 1
            || image.texture_view_descriptor.is_some()
            || !(repeats || matches!(image.sampler, ImageSampler::Default))
        {
            return Err("Project v1 requires single-level 2D images with default sampler".into());
        }
        let format = match image.texture_descriptor.format {
            TextureFormat::Rgba8UnormSrgb => ImageFormat::Rgba8Srgb,
            TextureFormat::Rgba16Float => ImageFormat::Rgba16Linear,
            TextureFormat::Rgba8Unorm => ImageFormat::Rgba8,
            TextureFormat::Bgra8UnormSrgb => ImageFormat::Bgra8Srgb,
            TextureFormat::Bgra8Unorm => ImageFormat::Bgra8,
            _ => return Err("Unsupported project image format".into()),
        };
        Ok((format, repeats))
    }
    pub fn capture(image: &Image) -> Result<Self, String> {
        let (format, repeats) = Self::format_of(image)?;
        let out = Self {
            width: image.width(),
            height: image.height(),
            format,
            data: image
                .data
                .clone()
                .ok_or("Missing CPU-readable project image asset")?
                .into(),
            repeats,
        };
        out.validate()?;
        Ok(out)
    }
    pub(crate) fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn byte_count(&self) -> usize {
        self.data.len()
    }
    pub fn validate(&self) -> Result<(), String> {
        Self::check_size((self.width, self.height), self.format, self.data.len())?;
        if matches!(self.format, ImageFormat::Rgba16Linear)
            && self
                .data
                .as_chunks::<8>()
                .0
                .par_iter()
                .with_min_len(16384)
                .any(|&p| {
                    let rgba = crate::paint_pixels::decode(p);
                    !rgba.into_iter().all(f32::is_finite) || !(0. ..=1.).contains(&rgba[3])
                })
        {
            return Err("Invalid linear texture color or alpha".into());
        }
        Ok(())
    }
    fn check_size(
        (width, height): (u32, u32),
        format: ImageFormat,
        bytes: usize,
    ) -> Result<(), String> {
        let wide = matches!(format, ImageFormat::Rgba16Linear);
        let stride = if wide { 8 } else { 4 };
        if !painting::valid_extent(width, height)
            || (width as usize)
                .checked_mul(height as usize)
                .and_then(|v| v.checked_mul(stride))
                != Some(bytes)
        {
            return Err("Invalid or over-limit project image".into());
        }
        Ok(())
    }
    pub fn restore(self) -> Image {
        let mut image = Image::new(
            Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            std::sync::Arc::unwrap_or_clone(self.data),
            match self.format {
                ImageFormat::Rgba8Srgb => TextureFormat::Rgba8UnormSrgb,
                ImageFormat::Rgba8 => TextureFormat::Rgba8Unorm,
                ImageFormat::Rgba16Linear => TextureFormat::Rgba16Float,
                ImageFormat::Bgra8Srgb => TextureFormat::Bgra8UnormSrgb,
                ImageFormat::Bgra8 => TextureFormat::Bgra8Unorm,
            },
            RenderAssetUsages::default(),
        );
        if self.repeats {
            image.sampler = repeating();
        }
        image
    }
}
/// Images that materials refer to by number, so one used by many objects is saved
/// once.
#[derive(Default)]
pub(crate) struct TextureTable {
    /// Colour textures of several objects. All others stay with their object.
    shared: HashSet<AssetId<Image>>,
    places: HashMap<AssetId<Image>, u32>,
    pub documents: Vec<ImageDocument>,
}
impl TextureTable {
    pub fn new<'a>(materials: impl Iterator<Item = &'a StandardMaterial>) -> Self {
        let mut seen = HashSet::new();
        let ids = materials.filter_map(|m| Some(m.base_color_texture.as_ref()?.id()));
        Self {
            shared: ids.filter(|id| !seen.insert(*id)).collect(),
            ..Default::default()
        }
    }
    fn add(
        &mut self,
        texture: &Option<Handle<Image>>,
        images: &Assets<Image>,
    ) -> Result<Option<u32>, String> {
        let Some(texture) = texture else {
            return Ok(None);
        };
        if let Some(place) = self.places.get(&texture.id()) {
            return Ok(Some(*place));
        }
        let image = images.get(texture);
        let image = image.ok_or("Missing project material image asset")?;
        let place = u32::try_from(self.documents.len())
            .map_err(|_| "Project texture identifiers exhausted")?;
        self.documents.push(ImageDocument::capture(image)?);
        self.places.insert(texture.id(), place);
        Ok(Some(place))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
enum ColorDocument {
    Srgb([f32; 4]),
    Linear([f32; 4]),
}
impl ColorDocument {
    fn capture(c: Color) -> Result<Self, String> {
        match c {
            Color::Srgba(c) => Ok(Self::Srgb(c.to_f32_array())),
            Color::LinearRgba(c) => Ok(Self::Linear(c.to_f32_array())),
            _ => Err("Unsupported project material color space".into()),
        }
    }
    fn restore(&self) -> Color {
        match self {
            Self::Srgb(v) => Color::srgba(v[0], v[1], v[2], v[3]),
            Self::Linear(v) => Color::linear_rgba(v[0], v[1], v[2], v[3]),
        }
    }
    fn finite(&self) -> bool {
        match self {
            Self::Srgb(v) | Self::Linear(v) => v.iter().all(|v| v.is_finite()),
        }
    }
}
#[cfg_attr(
    all(feature = "agent", not(target_arch = "wasm32")),
    derive(schemars::JsonSchema)
)]
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum MaterialAlpha {
    Opaque,
    Mask(f32),
    Blend,
    Premultiplied,
    AlphaToCoverage,
    Add,
    Multiply,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MaterialDocument {
    color: ColorDocument,
    pub texture: Option<ImageDocument>,
    roughness: f32,
    metallic: f32,
    reflectance: f32,
    double_sided: bool,
    cull: Option<bool>,
    unlit: bool,
    fog: bool,
    alpha: MaterialAlpha,
    depth_bias: f32,
    #[serde(default, skip_serializing_if = "MoreDocument::is_empty")]
    more: MoreDocument,
}
/// What only some materials have. Textures are numbers of the project's list.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct MoreDocument {
    /// The colour texture, if several objects use it.
    #[serde(skip_serializing_if = "Option::is_none")]
    color_texture: Option<u32>,
    /// Roughness in green and metalness in blue.
    #[serde(skip_serializing_if = "Option::is_none")]
    surface_texture: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    normal_texture: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    occlusion_texture: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    emissive_texture: Option<u32>,
    /// Linear light given off, which may be brighter than one.
    #[serde(skip_serializing_if = "Option::is_none")]
    emissive: Option<[f32; 3]>,
    /// Strength and roughness of the coat.
    #[serde(skip_serializing_if = "Option::is_none")]
    clearcoat: Option<[f32; 2]>,
    /// How much longer highlights are in one direction, and its angle in radians.
    #[serde(skip_serializing_if = "Option::is_none")]
    anisotropy: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ior: Option<f32>,
    /// Thickness of a film in nanometres, and its index of refraction.
    #[serde(skip_serializing_if = "Option::is_none")]
    film: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dispersion: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    smoke: Option<pentimento_ipc::Smoke>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hair: Option<pentimento_ipc::Hair>,
}
impl MoreDocument {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    fn textures(&self) -> impl Iterator<Item = u32> {
        [
            self.color_texture,
            self.surface_texture,
            self.normal_texture,
            self.occlusion_texture,
            self.emissive_texture,
        ]
        .into_iter()
        .flatten()
    }
}
impl MaterialDocument {
    #[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
    pub(crate) fn set_finish(&mut self, srgb: [f32; 3], roughness: f32, metallic: f32) {
        let alpha = self.linear_color()[3];
        self.color = ColorDocument::Srgb([srgb[0], srgb[1], srgb[2], alpha]);
        self.roughness = roughness;
        self.metallic = metallic;
    }

    #[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
    pub(crate) fn apply_graph(&mut self, look: painting::procedural::EvenLook) {
        if let Some([r, g, b]) = look.color {
            self.color = ColorDocument::Linear([r, g, b, self.linear_color()[3]]);
        }
        if let Some(v) = look.roughness {
            self.roughness = v;
        }
        if let Some(v) = look.metallic {
            self.metallic = v;
        }
        if let Some(shades) = look.shading {
            self.reflectance = shades[painting::shading::Property::Reflections as usize];
        }
    }

    pub fn is_plain(&self) -> bool {
        self.more.is_empty()
    }
    /// The colour texture, which is here or in the project's list.
    pub fn color_image<'a>(&'a self, textures: &'a [ImageDocument]) -> Option<&'a ImageDocument> {
        let shared = self.more.color_texture;
        self.texture
            .as_ref()
            .or_else(|| textures.get(shared? as usize))
    }
    pub fn linear_color(&self) -> [f32; 4] {
        self.color.restore().to_linear().to_f32_array()
    }
    pub fn capture(
        m: &StandardMaterial,
        images: &Assets<Image>,
        textures: &mut TextureTable,
    ) -> Result<Self, String> {
        let d = StandardMaterial::default();
        macro_rules! require_default {($($field:ident),*)=>{if false $(|| m.$field!=d.$field)* {return Err("Unsupported project v1 material feature".into());}}}
        require_default!(
            base_color_channel,
            emissive_exposure_weight,
            emissive_channel,
            metallic_roughness_channel,
            specular_tint,
            diffuse_transmission,
            specular_transmission,
            thickness,
            attenuation_distance,
            attenuation_color,
            normal_map_channel,
            flip_normal_map_y,
            occlusion_channel,
            depth_map,
            parallax_depth_scale,
            parallax_mapping_method,
            max_parallax_layer_count,
            lightmap_exposure,
            opaque_render_method,
            deferred_lighting_pass_id,
            uv_transform
        );
        let shared = m
            .base_color_texture
            .as_ref()
            .is_some_and(|h| textures.shared.contains(&h.id()));
        let mut add = |texture| textures.add(texture, images);
        let more = MoreDocument {
            color_texture: match shared {
                true => add(&m.base_color_texture)?,
                false => None,
            },
            surface_texture: add(&m.metallic_roughness_texture)?,
            normal_texture: add(&m.normal_map_texture)?,
            occlusion_texture: add(&m.occlusion_texture)?,
            emissive_texture: add(&m.emissive_texture)?,
            emissive: (m.emissive != d.emissive).then_some([
                m.emissive.red,
                m.emissive.green,
                m.emissive.blue,
            ]),
            clearcoat: (m.clearcoat != d.clearcoat
                || m.clearcoat_perceptual_roughness != d.clearcoat_perceptual_roughness)
                .then_some([m.clearcoat, m.clearcoat_perceptual_roughness]),
            anisotropy: (m.anisotropy_strength != d.anisotropy_strength
                || m.anisotropy_rotation != d.anisotropy_rotation)
                .then_some([m.anisotropy_strength, m.anisotropy_rotation]),
            ior: (m.ior != d.ior).then_some(m.ior),
            film: None,
            dispersion: None,
            smoke: None,
            hair: None,
        };
        let out = Self {
            more,
            color: ColorDocument::capture(m.base_color)?,
            texture: m
                .base_color_texture
                .as_ref()
                .filter(|_| !shared)
                .map(|h| {
                    ImageDocument::capture(
                        images
                            .get(h)
                            .ok_or("Missing project material image asset")?,
                    )
                })
                .transpose()?,
            roughness: m.perceptual_roughness,
            metallic: m.metallic,
            reflectance: m.reflectance,
            double_sided: m.double_sided,
            cull: m.cull_mode.map(|f| f == Face::Back),
            unlit: m.unlit,
            fog: m.fog_enabled,
            alpha: match m.alpha_mode {
                AlphaMode::Opaque => MaterialAlpha::Opaque,
                AlphaMode::Mask(v) => MaterialAlpha::Mask(v),
                AlphaMode::Blend => MaterialAlpha::Blend,
                AlphaMode::Premultiplied => MaterialAlpha::Premultiplied,
                AlphaMode::AlphaToCoverage => MaterialAlpha::AlphaToCoverage,
                AlphaMode::Add => MaterialAlpha::Add,
                AlphaMode::Multiply => MaterialAlpha::Multiply,
            },
            depth_bias: m.depth_bias,
        };
        out.validate()?;
        Ok(out)
    }
    pub fn validate(&self) -> Result<(), String> {
        if !self.color.finite()
            || ![
                self.roughness,
                self.metallic,
                self.reflectance,
                self.depth_bias,
            ]
            .iter()
            .all(|v| v.is_finite())
            || matches!(self.alpha,MaterialAlpha::Mask(v) if !v.is_finite())
        {
            return Err("Invalid project material numbers".into());
        }
        if let Some(t) = &self.texture {
            t.validate()?;
        }
        let light = self.more.emissive.unwrap_or_default();
        let coat = self.more.clearcoat.unwrap_or_default();
        if !light.iter().all(|v| (0.0..=f32::MAX).contains(v))
            || !coat.iter().all(|v| (0.0..=1.0).contains(v))
            || !self.optics().is_valid()
            || self.texture.is_some() && self.more.color_texture.is_some()
        {
            return Err("Invalid project material numbers".into());
        }
        Ok(())
    }
    /// Whether the project's list has every texture of the material.
    pub fn has_textures(&self, textures: &[ImageDocument]) -> bool {
        self.more.textures().all(|t| (t as usize) < textures.len())
    }
    /// `textures` are those of the project's list.
    pub fn restore(
        self,
        images: &mut Assets<Image>,
        textures: &[Handle<Image>],
    ) -> StandardMaterial {
        let shared = |place: Option<u32>| place.map(|p| textures[p as usize].clone());
        let base = self.standard();
        StandardMaterial {
            base_color_texture: self
                .texture
                .map(|i| images.add(i.restore()))
                .or(shared(self.more.color_texture)),
            metallic_roughness_texture: shared(self.more.surface_texture),
            normal_map_texture: shared(self.more.normal_texture),
            occlusion_texture: shared(self.more.occlusion_texture),
            emissive_texture: shared(self.more.emissive_texture),
            ..base
        }
    }

    fn optics(&self) -> Optics {
        let usual = Optics::default();
        let [stretch, turn] = self.more.anisotropy.unwrap_or_default();
        let [film, film_ior] = self.more.film.unwrap_or([usual.film, usual.film_ior]);
        Optics {
            stretch,
            stretch_angle: turn.to_degrees(),
            film,
            film_ior,
            ior: self.more.ior.unwrap_or(usual.ior),
            dispersion: self.more.dispersion.unwrap_or(usual.dispersion),
            smoke: self.more.smoke,
            hair: self.more.hair,
        }
    }

    /// What only the path tracer shows.
    pub(crate) fn waves(&self) -> Waves {
        Waves::of(&self.optics())
    }

    pub(crate) fn with_waves(mut self, waves: Waves) -> Self {
        let usual = Waves::default();
        self.more.film = ((waves.film, waves.film_ior) != (usual.film, usual.film_ior))
            .then_some([waves.film, waves.film_ior]);
        self.more.dispersion = (waves.dispersion != usual.dispersion).then_some(waves.dispersion);
        self.more.smoke = waves.smoke;
        self.more.hair = waves.hair;
        self
    }

    /// Material parameters without allocating the underlying texture assets.
    fn standard(&self) -> StandardMaterial {
        let usual = StandardMaterial::default();
        let coat = self.more.clearcoat;
        StandardMaterial {
            base_color: self.color.restore(),
            base_color_channel: UvChannel::Uv0,
            emissive: self
                .more
                .emissive
                .map_or(usual.emissive, |[r, g, b]| LinearRgba::rgb(r, g, b)),
            clearcoat: coat.map_or(usual.clearcoat, |c| c[0]),
            clearcoat_perceptual_roughness: coat
                .map_or(usual.clearcoat_perceptual_roughness, |c| c[1]),
            anisotropy_strength: self.more.anisotropy.unwrap_or_default()[0],
            anisotropy_rotation: self.more.anisotropy.unwrap_or_default()[1],
            ior: self.more.ior.unwrap_or(usual.ior),
            perceptual_roughness: self.roughness,
            metallic: self.metallic,
            reflectance: self.reflectance,
            double_sided: self.double_sided,
            cull_mode: self.cull.map(|b| if b { Face::Back } else { Face::Front }),
            unlit: self.unlit,
            fog_enabled: self.fog,
            alpha_mode: match self.alpha {
                MaterialAlpha::Opaque => AlphaMode::Opaque,
                MaterialAlpha::Mask(v) => AlphaMode::Mask(v),
                MaterialAlpha::Blend => AlphaMode::Blend,
                MaterialAlpha::Premultiplied => AlphaMode::Premultiplied,
                MaterialAlpha::AlphaToCoverage => AlphaMode::AlphaToCoverage,
                MaterialAlpha::Add => AlphaMode::Add,
                MaterialAlpha::Multiply => AlphaMode::Multiply,
            },
            depth_bias: self.depth_bias,
            ..default()
        }
    }
}

// The same model may occur more than once. Redrawing one copy must leave
// every other object's original texture references intact.
#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
#[path = "project_repaint.rs"]
mod repaint;
