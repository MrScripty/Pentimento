//! Inspect and edit a material without loading a scene or copying image pixels.
use super::*;
use crate::object_material::OwnMaterial;
use crate::texture_sampling::Pixels;
use crate::waves::Waves;
use pentimento_ipc::ObjectMaterial;
use schemars::JsonSchema;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureSlot {
    BaseColor,
    MetallicRoughness,
    Normal,
    Occlusion,
    Emissive,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct TextureInfo {
    pub slot: TextureSlot,
    pub size: [u32; 2],
    pub srgb: bool,
    /// Bits per channel of the stored texture. 16 denotes signed linear
    /// Rec.709 half floats. Color and data use different 8-bit formats.
    pub bits_per_channel: u8,
    pub repeat: bool,
}

impl TextureSlot {
    const ALL: [Self; 5] = [
        Self::BaseColor,
        Self::MetallicRoughness,
        Self::Normal,
        Self::Occlusion,
        Self::Emissive,
    ];

    pub(crate) fn is_color(self) -> bool {
        matches!(self, Self::BaseColor | Self::Emissive)
    }

    pub(crate) fn load(
        self,
        path: &Path,
        repeat: bool,
        source_space: Option<pentimento_color::SourceSpace>,
    ) -> Result<ImageDocument, String> {
        let image = crate::import::read_map(path, self.is_color(), source_space)?;
        // Consume the decoder's buffer. No second copy of a large texture
        // should be necessary to turn it into an immutable project asset.
        let (format, _) = ImageDocument::format_of(&image)?;
        let out = ImageDocument {
            width: image.width(),
            height: image.height(),
            format,
            data: image.data.ok_or("Missing texture pixels")?.into(),
            repeats: repeat,
        };
        out.validate()?;
        Ok(out)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Cull {
    None,
    Front,
    Back,
}

/// Rasterization and transparency settings kept separately from the material
/// sliders. Alpha mask uses a cutoff in [0, 1].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MaterialDisplay {
    pub alpha: MaterialAlpha,
    pub cull: Cull,
    pub unlit: bool,
    pub fog: bool,
    pub depth_bias: f32,
}

impl MaterialDocument {
    pub(crate) fn values(&self) -> ObjectMaterial {
        OwnMaterial::from_standard(&self.standard())
            .with_waves(self.waves())
            .values
    }

    pub(crate) fn update_values(
        &mut self,
        values: ObjectMaterial,
        graph: bool,
    ) -> Result<(), String> {
        crate::object_material::validate(&values)?;
        let mut material = self.standard();
        let before = OwnMaterial::from_standard(&material).with_waves(self.waves());
        let old = &before.values;
        if graph
            && (
                values.color,
                values.roughness,
                values.metallic,
                values.reflectance,
            ) != (old.color, old.roughness, old.metallic, old.reflectance)
        {
            return Err(
                "Edit the surface graph or detach it before overriding its channels".into(),
            );
        }
        let waves = Waves::of(&values.optics);
        before.with(values.clone()).apply_all(&mut material, None);
        let new = Self::capture(&material, &Assets::default(), &mut TextureTable::default())?
            .with_waves(waves);
        // Avoid rounding an unchanged linear color through the sRGB controls.
        if (values.color, values.opacity) != (old.color, old.opacity) {
            self.color = new.color;
        }
        self.roughness = new.roughness;
        self.metallic = new.metallic;
        self.reflectance = new.reflectance;
        self.double_sided = new.double_sided;
        self.cull = new.cull;
        self.alpha = new.alpha;
        if (values.emissive, values.emissive_strength) != (old.emissive, old.emissive_strength) {
            self.more.emissive = new.more.emissive;
        }
        self.more.clearcoat = new.more.clearcoat;
        self.more.anisotropy = new.more.anisotropy;
        self.more.ior = new.more.ior;
        self.more.film = new.more.film;
        self.more.dispersion = new.more.dispersion;
        Ok(())
    }

    pub(crate) fn display(&self) -> MaterialDisplay {
        MaterialDisplay {
            alpha: self.alpha,
            cull: match self.cull {
                Some(true) => Cull::Back,
                Some(false) => Cull::Front,
                None => Cull::None,
            },
            unlit: self.unlit,
            fog: self.fog,
            depth_bias: self.depth_bias,
        }
    }

    pub(crate) fn set_display(&mut self, display: MaterialDisplay) -> Result<(), String> {
        if matches!(display.alpha, MaterialAlpha::Mask(v) if !(0.0..=1.0).contains(&v))
            || !display.depth_bias.is_finite()
        {
            return Err("Use a finite depth bias and alpha cutoff in [0, 1]".into());
        }
        self.alpha = display.alpha;
        self.cull = match display.cull {
            Cull::Back => Some(true),
            Cull::Front => Some(false),
            Cull::None => None,
        };
        self.unlit = display.unlit;
        self.fog = display.fog;
        self.depth_bias = display.depth_bias;
        Ok(())
    }

    fn image<'a>(
        &'a self,
        textures: &'a [ImageDocument],
        slot: TextureSlot,
    ) -> Option<&'a ImageDocument> {
        let index = match slot {
            TextureSlot::BaseColor => return self.color_image(textures),
            TextureSlot::MetallicRoughness => self.more.surface_texture,
            TextureSlot::Normal => self.more.normal_texture,
            TextureSlot::Occlusion => self.more.occlusion_texture,
            TextureSlot::Emissive => self.more.emissive_texture,
        }?;
        textures.get(index as usize)
    }

    pub(crate) fn maps(&self, textures: &[ImageDocument]) -> Vec<TextureInfo> {
        TextureSlot::ALL
            .into_iter()
            .filter_map(|slot| {
                let image = self.image(textures, slot)?;
                Some(TextureInfo {
                    slot,
                    size: [image.width, image.height],
                    srgb: image.srgb(),
                    bits_per_channel: if matches!(image.format, ImageFormat::Rgba16Linear) {
                        16
                    } else {
                        8
                    },
                    repeat: image.repeats,
                })
            })
            .collect()
    }

    pub(crate) fn replace_map(
        &mut self,
        textures: &mut Vec<ImageDocument>,
        slot: TextureSlot,
        map: Option<ImageDocument>,
    ) -> Result<(), String> {
        let place = match slot {
            TextureSlot::BaseColor => {
                self.texture = map;
                self.more.color_texture = None;
                return Ok(());
            }
            TextureSlot::MetallicRoughness => &mut self.more.surface_texture,
            TextureSlot::Normal => &mut self.more.normal_texture,
            TextureSlot::Occlusion => &mut self.more.occlusion_texture,
            TextureSlot::Emissive => &mut self.more.emissive_texture,
        };
        *place = if let Some(map) = map {
            let index =
                u32::try_from(textures.len()).map_err(|_| "No texture identifiers remain")?;
            textures.push(map);
            Some(index)
        } else {
            None
        };
        Ok(())
    }

    pub(crate) fn sample(
        &self,
        textures: &[ImageDocument],
        slot: TextureSlot,
        uv0: [f32; 2],
    ) -> Result<[f32; 4], String> {
        if !uv0.iter().all(|v| v.is_finite()) {
            return Err("Use a finite mesh texture coordinate".into());
        }
        let image = self
            .image(textures, slot)
            .ok_or("This object has no texture in that slot")?;
        let sample = Pixels {
            width: image.width,
            height: image.height,
            rgba: &image.data,
            half: matches!(image.format, ImageFormat::Rgba16Linear),
            srgb: image.srgb(),
            repeats: image.repeats,
        }
        .sample(uv0.into());
        let mut rgba = sample.to_array();
        if matches!(image.format, ImageFormat::Bgra8Srgb | ImageFormat::Bgra8) {
            rgba.swap(0, 2);
        }
        Ok(rgba)
    }
}

impl ImageDocument {
    fn srgb(&self) -> bool {
        matches!(self.format, ImageFormat::Rgba8Srgb | ImageFormat::Bgra8Srgb)
    }
}
