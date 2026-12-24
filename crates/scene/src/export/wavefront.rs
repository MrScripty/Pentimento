//! Writes an OBJ file, its materials and its images side by side.

use super::{Look, Picture, Scene};
use bevy::prelude::*;
use rayon::prelude::*;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Lines written by one task.
const PART: usize = 1 << 14;

/// Turn values into lines of text on all processors, in order.
fn lines<T: Sync>(
    values: &[T],
    line: impl Fn(&T, &mut String) + Sync,
    file: &mut impl Write,
) -> std::io::Result<()> {
    let written: Vec<String> = values
        .par_chunks(PART)
        .map(|part| {
            let mut text = String::with_capacity(part.len() * 32);
            part.iter().for_each(|value| line(value, &mut text));
            text
        })
        .collect();
    written
        .iter()
        .try_for_each(|text| file.write_all(text.as_bytes()))
}

/// Names are read up to the end of the line.
fn one_line(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name = name.trim();
    if name.is_empty() { "Object" } else { name }.to_owned()
}

/// An image of a material.
struct Map {
    /// The end of its file name.
    kind: &'static str,
    picture: usize,
    /// The only channel to write, as gray.
    channel: Option<usize>,
    /// The number of the material that belongs to the image. Most programs ignore the
    /// numbers beside an image, so the image contains it.
    factor: [f32; 3],
}

fn maps(look: &Look) -> Vec<Map> {
    let from = &look.from;
    let color = from.base_color.to_linear();
    [
        (
            "color",
            look.color,
            None,
            [color.red, color.green, color.blue],
        ),
        // Read as separate gray images.
        (
            "roughness",
            look.surface,
            Some(1),
            [from.perceptual_roughness; 3],
        ),
        ("metalness", look.surface, Some(2), [from.metallic; 3]),
        ("normal", look.normal, None, [1.0; 3]),
        // Its strength can exceed what an image holds.
        ("emission", look.emissive, None, [1.0; 3]),
    ]
    .into_iter()
    .filter_map(|(kind, picture, channel, factor)| {
        Some(Map {
            kind,
            picture: picture?,
            channel,
            factor,
        })
    })
    .collect()
}

impl Map {
    /// The pixels to write, unless they are those of the picture.
    fn pixels(&self, picture: &Picture) -> Option<Vec<u8>> {
        if self.channel.is_none() && self.factor == [1.0; 3] {
            return None;
        }
        let scaled = self.factor.map(|factor| {
            std::array::from_fn::<u8, 256, _>(|v| match picture.srgb {
                true => {
                    let light = Srgba::gamma_function(v as f32 / 255.0) * factor;
                    (Srgba::gamma_function_inverse(light) * 255.0).round() as u8
                }
                false => (v as f32 * factor).round() as u8,
            })
        });
        let pixels = picture.rgba.par_chunks_exact(4).flat_map_iter(|p| {
            let value = |i: usize| scaled[i][usize::from(p[self.channel.unwrap_or(i)])];
            let alpha = if self.channel.is_some() { 255 } else { p[3] };
            [value(0), value(1), value(2), alpha]
        });
        Some(pixels.collect())
    }
}

fn describe(index: usize, look: &Look, names: &[(&str, String)]) -> String {
    let from = &look.from;
    let has = |kind| names.iter().any(|(k, _)| *k == kind);
    let mut color = from.base_color.to_linear();
    if has("color") {
        color = LinearRgba::WHITE.with_alpha(color.alpha);
    }
    let surface = has("roughness");
    let mut text = format!(
        "newmtl material{index}\nKd {} {} {}\nd {}\nPr {}\nPm {}\nNs {}\nillum 2\n",
        color.red,
        color.green,
        color.blue,
        match from.alpha_mode {
            AlphaMode::Opaque => 1.0,
            _ => color.alpha,
        },
        if surface {
            1.0
        } else {
            from.perceptual_roughness
        },
        if surface { 1.0 } else { from.metallic },
        (1.0 - from.perceptual_roughness).powi(2) * 1000.0,
    );
    let light = from.emissive;
    if light.red + light.green + light.blue > 0.0 {
        let _ = writeln!(text, "Ke {} {} {}", light.red, light.green, light.blue);
    }
    if from.clearcoat > 0.0 {
        let _ = writeln!(text, "Pc {}", from.clearcoat);
    }
    for (kind, name) in names {
        let keyword = match *kind {
            "color" => "map_Kd",
            "roughness" => "map_Pr",
            "metalness" => "map_Pm",
            "normal" => "map_Bump -bm 1.0",
            _ => "map_Ke",
        };
        let _ = writeln!(text, "{keyword} {name}");
        if *kind == "color" && !matches!(from.alpha_mode, AlphaMode::Opaque) {
            let _ = writeln!(text, "map_d {name}");
        }
    }
    text.push('\n');
    text
}

pub(super) fn write(scene: &Scene, path: &Path, replace: bool) -> Result<(), String> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let library = path.with_extension("mtl");
    let mut images: Vec<(PathBuf, Map)> = Vec::new();
    let mut materials = String::new();
    for (i, look) in scene.looks.iter().enumerate() {
        let mut names = Vec::new();
        for map in maps(look) {
            let name = format!("{stem}-{i}-{}.png", map.kind);
            names.push((map.kind, name.clone()));
            images.push((path.with_file_name(name), map));
        }
        materials += &describe(i, look, &names);
    }
    // Look at every name before anything is written.
    let files = images.iter().map(|(path, _)| path).chain([&library]);
    if let Some(path) = files.filter(|_| !replace).find(|path| path.exists()) {
        return Err(super::taken(path));
    }
    images.par_iter().try_for_each(|(path, map)| {
        let picture = &scene.pictures[map.picture];
        let pixels = map.pixels(picture);
        let png = picture.png(pixels.as_deref().unwrap_or(&picture.rgba))?;
        super::write_file(path, replace, |file| file.write_all(&png))
    })?;
    super::write_file(&library, replace, |file| {
        file.write_all(materials.as_bytes())
    })?;
    super::write_file(path, replace, |file| {
        let library = library.file_name().unwrap_or_default().to_string_lossy();
        writeln!(file, "# Pentimento\nmtllib {library}")?;
        // Vertices are numbered over the whole file.
        let (mut first, mut first_uv) = (1u64, 1u64);
        for piece in &scene.pieces {
            writeln!(file, "o {}", one_line(&piece.name))?;
            let affine = piece.place.compute_affine();
            let normals = affine.matrix3.inverse().transpose();
            let mirrored = affine.matrix3.determinant() < 0.0;
            let place = |p: &[f32; 3], text: &mut String| {
                let p = affine.transform_point3((*p).into());
                let _ = writeln!(text, "v {} {} {}", p.x, p.y, p.z);
            };
            lines(&piece.positions, place, file)?;
            let turn = |n: &[f32; 3], text: &mut String| {
                let n = (normals * Vec3A::from(*n)).normalize_or_zero();
                let _ = writeln!(text, "vn {:.5} {:.5} {:.5}", n.x, n.y, n.z);
            };
            lines(&piece.normals, turn, file)?;
            let uv = |uv: &[f32; 2], text: &mut String| {
                let _ = writeln!(text, "vt {} {}", uv[0], 1.0 - uv[1]);
            };
            lines(&piece.uvs, uv, file)?;
            writeln!(file, "usemtl material{}", piece.material)?;
            let textured = !piece.uvs.is_empty();
            let face = |t: &[u32; 3], text: &mut String| {
                let [a, b, c] = *t;
                let t = if mirrored { [a, c, b] } else { [a, b, c] };
                text.push('f');
                for v in t.map(u64::from) {
                    let at = v + first;
                    let _ = match textured {
                        true => write!(text, " {at}/{}/{at}", v + first_uv),
                        false => write!(text, " {at}//{at}"),
                    };
                }
                text.push('\n');
            };
            lines(piece.indices.as_chunks::<3>().0, face, file)?;
            first += piece.positions.len() as u64;
            first_uv += piece.uvs.len() as u64;
        }
        Ok(())
    })
}
