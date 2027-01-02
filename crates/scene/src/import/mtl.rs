//! Materials beside OBJ files.

use super::source::Source;
use super::text::{number, words};
use super::textures::{File, Texture, is_normal_map};
use super::{Draft, Material};
use bevy::prelude::*;
use std::borrow::Cow;

/// One `newmtl` block. Images are names of files.
#[derive(Clone, Debug, Default)]
pub(super) struct Description {
    name: String,
    color: Option<[f32; 3]>,
    emission: [f32; 3],
    opacity: Option<f32>,
    shininess: Option<f32>,
    roughness: Option<f32>,
    metallic: Option<f32>,
    clearcoat: Option<f32>,
    color_image: Option<String>,
    opacity_image: Option<String>,
    emission_image: Option<String>,
    normal_image: Option<String>,
    roughness_image: Option<String>,
    metallic_image: Option<String>,
}

#[derive(Default)]
pub(super) struct Library(Vec<Description>);

/// The file name after the options of an image, such as `-bm 1.0`.
fn image_name(line: &[u8], keyword: &[u8]) -> Option<String> {
    let mut rest = line.trim_ascii().get(keyword.len()..)?.trim_ascii();
    loop {
        let option = words(rest).next()?;
        let values = match option {
            b"-blendu" | b"-blendv" | b"-boost" | b"-cc" | b"-clamp" | b"-imfchan" | b"-texres"
            | b"-bm" | b"-type" => 1..=1,
            b"-mm" => 2..=2,
            // One to three numbers.
            b"-o" | b"-s" | b"-t" => 1..=3,
            _ => return Some(String::from_utf8_lossy(rest).into_owned()),
        };
        rest = rest[option.len()..].trim_ascii_start();
        for i in 1..=*values.end() {
            let word = words(rest).next()?;
            if i > *values.start() && number(word).is_none() {
                break;
            }
            rest = rest[word.len()..].trim_ascii_start();
        }
    }
}

impl Library {
    pub fn read(&mut self, text: &[u8]) {
        for line in text.split(|c| *c == b'\n') {
            let mut words = words(line);
            let Some(keyword) = words.next() else {
                continue;
            };
            if keyword == b"newmtl" {
                let name = line.trim_ascii()[keyword.len()..].trim_ascii();
                self.0.push(Description {
                    name: String::from_utf8_lossy(name).into_owned(),
                    ..default()
                });
                continue;
            }
            let Some(m) = self.0.last_mut() else {
                continue;
            };
            let mut value = || words.next().and_then(number).filter(|v| v.is_finite());
            let image = || image_name(line, keyword);
            match keyword.to_ascii_lowercase().as_slice() {
                b"kd" => m.color = value().map(|r| [r, value().unwrap_or(r), value().unwrap_or(r)]),
                b"ke" => {
                    if let Some(r) = value() {
                        m.emission = [r, value().unwrap_or(r), value().unwrap_or(r)];
                    }
                }
                b"d" => m.opacity = value(),
                b"tr" => m.opacity = value().map(|v| 1.0 - v),
                b"ns" => m.shininess = value(),
                b"pr" => m.roughness = value(),
                b"pm" => m.metallic = value(),
                b"pc" => m.clearcoat = value(),
                b"map_kd" => m.color_image = image(),
                b"map_d" => m.opacity_image = image(),
                b"map_ke" => m.emission_image = image(),
                b"norm" | b"map_bump" | b"bump" | b"map_norm" => m.normal_image = image(),
                b"map_pr" => m.roughness_image = image(),
                b"map_pm" => m.metallic_image = image(),
                _ => {}
            }
        }
    }

    pub fn get(&self, name: &str) -> Option<&Description> {
        self.0.iter().find(|m| m.name == name)
    }
}

/// Add a material and its images to a draft.
pub(super) fn add(
    draft: &mut Draft<'static>,
    from: &Description,
    source: &Source,
) -> Result<usize, String> {
    let mut file = |name: &Option<String>| -> Option<File<'static>> {
        match source.read_image(name.as_ref()?) {
            Ok(bytes) => Some(Cow::Owned(bytes)),
            Err(problem) => {
                draft.note(problem);
                None
            }
        }
    };
    let color = file(&from.color_image);
    let alpha = file(&from.opacity_image).filter(|_| from.opacity_image != from.color_image);
    let emissive = file(&from.emission_image);
    let normal = file(&from.normal_image);
    let roughness = file(&from.roughness_image);
    let metallic = file(&from.metallic_image);
    let normal = match normal {
        Some(image) if !is_normal_map(&image)? => {
            draft.note("Height maps were left out. Use normal maps instead.");
            None
        }
        image => image,
    };
    let unit = |v: f32| v.clamp(0.0, 1.0);
    let has = |image: &Option<File>| image.is_some();
    let opacity = unit(from.opacity.unwrap_or(1.0));
    let [r, g, b] = match from.color {
        // Many programs leave the colour black or gray when there is an image.
        _ if has(&color) => [1.0; 3],
        Some(color) => color.map(unit),
        None => [0.8; 3],
    };
    let emission = Vec3::from(from.emission)
        .max(Vec3::ZERO)
        .min(Vec3::splat(1.0e4));
    let emission = if has(&emissive) && emission == Vec3::ZERO {
        Vec3::ONE
    } else {
        emission
    };
    let standard = StandardMaterial {
        base_color: Color::linear_rgba(r, g, b, opacity),
        perceptual_roughness: match (from.roughness, from.shininess) {
            _ if has(&roughness) => 1.0,
            (Some(roughness), _) => unit(roughness),
            (None, Some(shine)) => 1.0 - unit(shine / 1000.0).sqrt(),
            (None, None) => 0.5,
        },
        metallic: match has(&metallic) {
            true => 1.0,
            false => unit(from.metallic.unwrap_or(0.0)),
        },
        clearcoat: unit(from.clearcoat.unwrap_or(0.0)),
        emissive: LinearRgba::rgb(emission.x, emission.y, emission.z),
        alpha_mode: match opacity < 1.0 || has(&alpha) {
            true => AlphaMode::Blend,
            false => AlphaMode::Opaque,
        },
        ..default()
    };
    let mut texture = |t: Texture<'static>| {
        draft.textures.push(t);
        draft.textures.len() - 1
    };
    let material = Material {
        waves: default(),
        standard,
        finish: Default::default(),
        color: color.map(|image| texture(Texture::Color { image, alpha })),
        surface: (has(&roughness) || has(&metallic)).then(|| {
            texture(Texture::Surface {
                roughness,
                metallic,
            })
        }),
        normal: normal.map(|image| {
            texture(Texture::Normal {
                image,
                strength: 1.0,
            })
        }),
        emissive: emissive.map(|image| texture(Texture::Color { image, alpha: None })),
        occlusion: None,
        clamped: false,
    };
    draft.materials.push(material);
    Ok(draft.materials.len() - 1)
}

#[cfg(test)]
mod tests {
    use super::super::tests::Folder;
    use super::super::textures::tests::png;
    use super::*;

    #[test]
    fn values_and_images_reach_the_material() {
        let folder = Folder::new();
        let write = |name: &str, bytes: &[u8]| std::fs::write(folder.0.join(name), bytes).unwrap();
        write("m.obj", b"");
        write("wood grain.png", &png(2, 2, |_, _| [90, 60, 30, 255]));
        write("n.png", &png(2, 2, |_, _| [128, 128, 255, 255]));
        write("height.png", &png(2, 2, |x, _| [x as u8 * 99; 4]));
        let (source, _) = Source::open(&folder.0.join("m.obj")).unwrap();
        let mut library = Library::default();
        library.read(
            b"newmtl wood 1\nKd 0 0 0\nNs 250\nmap_Kd -s 1 1 1 -bm 0.5 wood grain.png\n\
              map_Bump -bm 1.0 n.png\n\nnewmtl glass\nKd 0.5 0.25 1\nd 0.3\nPr 0.1\nPm 2\nKe nan\n\
              bump height.png\nmap_Ke /tmp/glow.png\n",
        );
        let mut draft = Draft::default();
        let wood = add(&mut draft, library.get("wood 1").unwrap(), &source).unwrap();
        let wood = draft.materials[wood].clone();
        assert_eq!(wood.standard.base_color, Color::linear_rgb(1.0, 1.0, 1.0));
        assert_eq!(wood.standard.perceptual_roughness, 0.5);
        assert!(wood.color.is_some() && wood.normal.is_some());
        assert!(draft.notes.is_empty(), "{:?}", draft.notes);
        let glass = add(&mut draft, library.get("glass").unwrap(), &source).unwrap();
        let glass = &draft.materials[glass];
        assert_eq!(
            glass.standard.base_color,
            Color::linear_rgba(0.5, 0.25, 1.0, 0.3)
        );
        assert_eq!(glass.standard.metallic, 1.0);
        assert_eq!(glass.standard.emissive, LinearRgba::rgb(0.0, 0.0, 0.0));
        assert!(glass.normal.is_none() && glass.emissive.is_none());
        assert_eq!(draft.notes.len(), 2, "{:?}", draft.notes);
        assert!(library.get("none").is_none());
    }
}
