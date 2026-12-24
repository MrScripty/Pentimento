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
    let notes: String = images.iter().filter_map(|i| i.note.as_deref()).collect();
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
        "Exported {} to {}.{notes}",
        written.join(", "),
        folder.display()
    ))
}

struct Picture {
    name: String,
    width: u32,
    height: u32,
    format: Format,
    data: Vec<u8>,
    /// What to tell the user about reading this image.
    note: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    /// Colour, as opposed to material values stored without a tone curve.
    Color,
    Values,
    /// Sixteen bits: finer steps than eight show as terraces on a surface.
    #[cfg(feature = "mesh_painting")]
    Gray16,
    #[cfg(feature = "mesh_painting")]
    Rgb16,
}
impl Format {
    fn png(self) -> (png::ColorType, png::BitDepth) {
        match self {
            Self::Color | Self::Values => (png::ColorType::Rgba, png::BitDepth::Eight),
            #[cfg(feature = "mesh_painting")]
            Self::Gray16 => (png::ColorType::Grayscale, png::BitDepth::Sixteen),
            #[cfg(feature = "mesh_painting")]
            Self::Rgb16 => (png::ColorType::Rgb, png::BitDepth::Sixteen),
        }
    }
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
        format: Format::Color,
        data: rgba,
        note: None,
    }])
}

#[cfg(feature = "mesh_painting")]
fn object_images(world: &mut World) -> Result<Vec<Picture>, String> {
    let entity = world
        .get_resource::<crate::PaintMode>()
        .and_then(|p| p.direct_target)
        .ok_or("Choose an object first by painting on it.")?;
    if let Some(p) = world.get::<crate::PaintableMesh>(entity) {
        crate::live_layers::settled(world, p.mesh_id, |_, _| true)?;
    }
    let name = world
        .get::<Name>(entity)
        .map_or_else(|| "object".into(), |n| file_name(n.as_str()));
    let texture = world
        .get::<crate::MeshPaintTexture>(entity)
        .ok_or("This object has no paint yet.")?;
    let images = world.resource::<Assets<Image>>();
    let picture = |handle: &Handle<Image>, kind: &str, format: Format| {
        let image = images.get(handle)?;
        let size = image.texture_descriptor.size;
        Some(Picture {
            name: format!("{name}-{kind}"),
            width: size.width,
            height: size.height,
            format,
            data: image.data.clone()?,
            note: None,
        })
    };
    let color = picture(&texture.image_handle, "color", Format::Color)
        .ok_or("This object's paint is not ready yet.")?;
    let mut pictures = vec![color];
    // Other programs take roughness and metalness as separate gray images.
    if let Some(painted) = world
        .get::<crate::material_paint::PaintedMaterial>(entity)
        .filter(|p| p.bound)
    {
        for (kind, channel) in [("roughness", 1), ("metalness", 2)] {
            let mut gray = picture(&painted.image, kind, Format::Values)
                .ok_or("This object's material is not ready yet.")?;
            for p in gray.data.chunks_exact_mut(4) {
                let v = p[channel];
                p.copy_from_slice(&[v, v, v, 255]);
            }
            pictures.push(gray);
        }
    }
    if let Some(relief) = world
        .get::<crate::painted_relief::PaintedRelief>(entity)
        .filter(|r| r.bound)
    {
        let mut normal = picture(&relief.image, "normal", Format::Rgb16)
            .ok_or("This object's relief is not ready yet.")?;
        normal.data = normal
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|texel| {
                let bits = u32::from_le_bytes(*texel);
                // Ten bits spread over sixteen.
                [0, 10, 20].map(|at| ((bits >> at & 1023) * 65535 / 1023) as u16)
            })
            .flat_map(u16::to_be_bytes)
            .collect();
        pictures.push(normal);
        pictures.push(height_image(world, entity, &name)?);
    }
    Ok(pictures)
}

/// The painted height of an object: middle gray lies on the surface.
#[cfg(feature = "mesh_painting")]
fn height_image(world: &World, entity: Entity, name: &str) -> Result<Picture, String> {
    let layers = world
        .get::<crate::PaintableMesh>(entity)
        .and_then(|p| {
            world
                .resource::<crate::MeshPaintingResource>()
                .uv_layers(p.mesh_id)
        })
        .ok_or("This object's paint has no layers")?;
    let document = layers.document();
    let (width, height) = (document.width, document.height);
    let heights = document
        .height_region(None, None, (0, 0, width, height))
        .values;
    let most = heights.iter().fold(0.0f32, |most, h| most.max(h.abs()));
    let step = if most > 0.0 { 32767.0 / most } else { 0.0 };
    let data = heights
        .iter()
        .flat_map(|h| (((h * step).round() as i32 + 32768) as u16).to_be_bytes())
        .collect();
    let scale = world
        .get::<GlobalTransform>(entity)
        .map_or(1.0, |t| t.affine().matrix3.determinant().abs().cbrt());
    let reach = most * scale / painting::SURFACE_BRUSH_UNIT;
    Ok(Picture {
        name: format!("{name}-height"),
        width,
        height,
        format: Format::Gray16,
        data,
        note: Some(format!(
            " In the height image middle gray is the surface; black and white are {reach:.3} cm below and above it."
        )),
    })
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
    let (color, depth) = image.format.png();
    encoder.set_color(color);
    encoder.set_depth(depth);
    if image.format == Format::Color {
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    }
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&image.data)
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
            format: Format::Color,
            data: vec![255, 0, 10, 255, 1, 2, 3, 128],
            note: None,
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
            assert_eq!(data, picture.data);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
