//! Saving finished paint as ordinary PNG images for other programs.

use bevy::prelude::*;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

/// Write the current canvas, or the textures of the current object, into a
/// folder. Existing files are never replaced. Returns what to tell the user.
pub(crate) fn export(world: &mut World, folder: &str) -> Result<String, String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err("Enter a folder to export the images to.".into());
    }
    let folder = Path::new(folder);
    if !folder.is_dir() {
        return Err(format!("There is no folder {}.", folder.display()));
    }
    #[cfg(feature = "mesh_painting")]
    let images = if crate::direct_uv_tool::is_direct(world) {
        object_images(world)?
    } else {
        canvas_image(world)?
    };
    #[cfg(not(feature = "mesh_painting"))]
    let images = canvas_image(world)?;
    let mut written = Vec::new();
    for image in images {
        let path = free_path(folder, &image.name);
        write_png(&path, &image).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
        written.push(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        );
    }
    Ok(format!(
        "Exported {} to {}.",
        written.join(", "),
        folder.display()
    ))
}

struct Picture {
    name: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    /// Colour, as opposed to material values stored without a tone curve.
    srgb: bool,
}

fn canvas_image(world: &mut World) -> Result<Vec<Picture>, String> {
    let id = crate::brush_ui::active_plane_id(world).ok_or("Open a canvas first.")?;
    let painting = world
        .get_resource::<crate::PaintingResource>()
        .ok_or("Canvas painting is unavailable.")?;
    let pipeline = painting
        .get_pipeline(id)
        .ok_or("There is nothing on the canvas yet.")?;
    let rgba = pipeline
        .layers
        .document_composite_pixels()
        .iter()
        .flat_map(|p| {
            let c = |v: f32| {
                let v = if p[3] > 0.0 { v / p[3] } else { 0.0 };
                (painting::pixel_filter::encode(v.clamp(0.0, 1.0)) * 255.0).round() as u8
            };
            [
                c(p[0]),
                c(p[1]),
                c(p[2]),
                (p[3].clamp(0.0, 1.0) * 255.0).round() as u8,
            ]
        })
        .collect();
    Ok(vec![Picture {
        name: format!("canvas-{id}"),
        width: pipeline.width(),
        height: pipeline.height(),
        rgba,
        srgb: true,
    }])
}

#[cfg(feature = "mesh_painting")]
fn object_images(world: &mut World) -> Result<Vec<Picture>, String> {
    let entity = world
        .get_resource::<crate::PaintMode>()
        .and_then(|p| p.direct_target)
        .ok_or("Choose an object first by painting on it.")?;
    let name = world
        .get::<Name>(entity)
        .map_or_else(|| "object".into(), |n| file_name(n.as_str()));
    let texture = world
        .get::<crate::MeshPaintTexture>(entity)
        .ok_or("This object has no paint yet.")?;
    let images = world.resource::<Assets<Image>>();
    let picture = |handle: &Handle<Image>, kind: &str, srgb: bool| {
        let image = images.get(handle)?;
        let size = image.texture_descriptor.size;
        Some(Picture {
            name: format!("{name}-{kind}"),
            width: size.width,
            height: size.height,
            rgba: image.data.clone()?,
            srgb,
        })
    };
    let color = picture(&texture.image_handle, "color", true)
        .ok_or("This object's paint is not ready yet.")?;
    let mut pictures = vec![color];
    // Other programs take roughness and metalness as separate gray images.
    if let Some(painted) = world
        .get::<crate::material_paint::PaintedMaterial>(entity)
        .filter(|p| p.bound)
    {
        for (kind, channel) in [("roughness", 1), ("metalness", 2)] {
            let mut gray = picture(&painted.image, kind, false)
                .ok_or("This object's material is not ready yet.")?;
            for p in gray.rgba.chunks_exact_mut(4) {
                let v = p[channel];
                p.copy_from_slice(&[v, v, v, 255]);
            }
            pictures.push(gray);
        }
    }
    Ok(pictures)
}

/// Letters and digits of an object's name, safe on every file system.
fn file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .take(64)
        .collect();
    let clean = clean.trim_matches('-');
    if clean.is_empty() { "object" } else { clean }.to_lowercase()
}

fn free_path(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(format!("{name}.png"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|i| folder.join(format!("{name}-{i}.png")))
        .find(|p| !p.exists())
        .expect("a free file name")
}

fn write_png(path: &Path, image: &Picture) -> Result<(), String> {
    let file = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if image.srgb {
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    }
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&image.rgba)
        .and_then(|()| writer.finish())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_images_read_back_and_never_replace_a_file() {
        let folder = std::env::temp_dir().join(format!(
            "pentimento-export-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let picture = Picture {
            name: file_name("My Cube / 2"),
            width: 2,
            height: 1,
            rgba: vec![255, 0, 10, 255, 1, 2, 3, 128],
            srgb: true,
        };
        assert_eq!(picture.name, "my-cube---2");
        for expected in ["my-cube---2.png", "my-cube---2-2.png"] {
            let path = free_path(&folder, &picture.name);
            assert_eq!(path.file_name().unwrap(), expected);
            write_png(&path, &picture).unwrap();
            let file = std::io::BufReader::new(std::fs::File::open(&path).unwrap());
            let mut reader = png::Decoder::new(file).read_info().unwrap();
            let mut data = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut data).unwrap();
            assert_eq!((info.width, info.height), (2, 1));
            assert_eq!(data, picture.rgba);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
