//! Save color as sRGB PNG or scene-linear EXR. Data maps retain their PNG encoding.

#[cfg(not(target_arch = "wasm32"))]
use crate::export::{ExportConfirmation, PublicationError};
use bevy::prelude::*;
use pentimento_color::ColorSpace;
use std::io::Write;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

/// Snapshot the finished PNG images of the active painting target. A browser
/// can download the complete set without access to the host filesystem.
pub fn paint_images(world: &mut World) -> Result<Vec<PaintImage>, String> {
    #[cfg(feature = "mesh_painting")]
    if crate::direct_uv_tool::is_direct(world) {
        let entity = world
            .get_resource::<crate::PaintMode>()
            .and_then(|p| p.direct_target)
            .ok_or("Choose an object first by painting on it.")?;
        return object_images(world, entity, None);
    }
    let id = crate::brush_ui::active_plane_id(world).ok_or("Open a canvas first.")?;
    canvas_image(world, id, None)
}

/// Export the entire set into one folder. A conflict names the complete set
/// of existing files before any new file is published.
#[cfg(not(target_arch = "wasm32"))]
fn publish(
    images: &[PaintImage],
    folder: &Path,
    approved: Option<Vec<PathBuf>>,
) -> Result<Vec<PathBuf>, PublicationError> {
    if !folder.is_dir() {
        return Err(format!("There is no folder {}.", folder.display()).into());
    }
    let automatic = approved.is_none();
    let approved = approved.unwrap_or_default();
    let primary = images
        .first()
        .ok_or_else(|| "There are no images to export.".to_string())?;
    let replace = approved.contains(&folder.join(primary.filename()));
    let confirmation =
        ExportConfirmation::new(move |paths| paths.iter().all(|p| approved.contains(p)));
    // The color image is the last file to appear. Retry the same journal on
    // a crash, then move on to the next suffix if this set already exists.
    for ordinal in 1u64.. {
        let names: Vec<_> = images
            .iter()
            .map(|image| {
                if ordinal == 1 {
                    folder.join(image.filename())
                } else {
                    folder.join(format!("{}-{ordinal}.{}", image.name, image.extension()))
                }
            })
            .collect();
        let batch = match crate::export::Batch::prepare(
            &names[0],
            names[1..].iter().cloned(),
            replace,
            Some(&confirmation),
        ) {
            Err(e) if automatic && !e.conflicts.is_empty() => continue,
            other => other?,
        };
        for (index, image) in images[1..].iter().chain([primary]).enumerate() {
            batch.write(index, |out| {
                if image.format == Format::Exr {
                    out.write_all(&image.data)
                } else {
                    image.write_png(out)
                }
            })?;
        }
        batch.publish()?;
        return Ok(names);
    }
    Err("No available file names for these images."
        .to_owned()
        .into())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn export(world: &mut World, folder: &str) -> Result<String, String> {
    let folder = folder.trim();
    if folder.is_empty() {
        return Err("Enter a folder to export the images to.".into());
    }
    let images = paint_images(world)?;
    let written = publish(&images, Path::new(folder), None)?;
    let names = written
        .iter()
        .map(|path| path.file_name().unwrap_or_default().to_string_lossy())
        .collect::<Vec<_>>();
    let notes: String = images
        .iter()
        .filter_map(|image| image.note.as_deref())
        .collect();
    Ok(format!("Exported {} to {folder}.{notes}", names.join(", ")))
}

#[cfg(all(feature = "agent", not(target_arch = "wasm32")))]
pub(crate) fn export_for(
    world: &World,
    entity: Entity,
    folder: &Path,
    approved: Vec<PathBuf>,
    output_space: Option<ColorSpace>,
) -> Result<Vec<PathBuf>, PublicationError> {
    let images = if let Some(canvas) = world.get::<crate::CanvasPlane>(entity) {
        canvas_image(world, canvas.plane_id, output_space)?
    } else {
        object_images(world, entity, output_space)?
    };
    publish(&images, folder, Some(approved))
}

/// Encodable color, channel, height or normal map.
pub struct PaintImage {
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
    #[cfg(not(target_arch = "wasm32"))]
    Exr,
    Values,
    /// Sixteen bits: finer steps than eight show as terraces on a surface.
    #[cfg(feature = "mesh_painting")]
    Gray16,
    #[cfg(feature = "mesh_painting")]
    Rgb16,
}
impl Format {
    fn png(self) -> std::io::Result<(png::ColorType, png::BitDepth)> {
        Ok(match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Exr => return Err(std::io::Error::other("Expected a PNG paint image")),
            Self::Color | Self::Values => (png::ColorType::Rgba, png::BitDepth::Eight),
            #[cfg(feature = "mesh_painting")]
            Self::Gray16 => (png::ColorType::Grayscale, png::BitDepth::Sixteen),
            #[cfg(feature = "mesh_painting")]
            Self::Rgb16 => (png::ColorType::Rgb, png::BitDepth::Sixteen),
        })
    }
}

fn canvas_image(
    world: &World,
    id: u32,
    #[allow(unused_variables)] output_space: Option<ColorSpace>,
) -> Result<Vec<PaintImage>, String> {
    let painting = world
        .get_resource::<crate::PaintingResource>()
        .ok_or("Canvas painting is unavailable.")?;
    let pipeline = painting
        .get_pipeline(id)
        .ok_or("There is nothing on the canvas yet.")?;
    let pixels = pipeline.layers.document_composite_pixels();
    let name = format!("canvas-{id}");
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(space) = output_space {
        if (pipeline.width() as usize).checked_mul(pipeline.height() as usize) != Some(pixels.len())
        {
            return Err("Invalid canvas paint storage".into());
        }
        // Canvas layers already store associated linear color.
        return Ok(vec![linear_image(
            name,
            pipeline.width(),
            pipeline.height(),
            space,
            |i| pixels[i],
        )?]);
    }
    let rgba = pixels
        .iter()
        .flat_map(|p| {
            let c = |v: f32| {
                let v = if p[3] > 0.0 { v / p[3] } else { 0.0 };
                painting::srgb::linear_to_srgb(v)
            };
            [
                c(p[0]),
                c(p[1]),
                c(p[2]),
                (p[3].clamp(0.0, 1.0) * 255.0).round() as u8,
            ]
        })
        .collect();
    Ok(vec![PaintImage {
        name,
        width: pipeline.width(),
        height: pipeline.height(),
        format: Format::Color,
        data: rgba,
        note: None,
    }])
}

#[cfg(feature = "mesh_painting")]
fn object_images(
    world: &World,
    entity: Entity,
    #[allow(unused_variables)] output_space: Option<ColorSpace>,
) -> Result<Vec<PaintImage>, String> {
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
        let bytes = image.data.as_deref()?;
        let half = format == Format::Color
            && image.texture_descriptor.format
                == bevy::render::render_resource::TextureFormat::Rgba16Float;
        let data = if half {
            bytes
                .as_chunks::<8>()
                .0
                .iter()
                .flat_map(|&p| {
                    let [r, g, b, a] = crate::paint_pixels::decode(p);
                    let [r, g, b] = [r, g, b].map(painting::srgb::linear_to_srgb);
                    [r, g, b, (a.clamp(0., 1.) * 255.).round() as u8]
                })
                .collect()
        } else {
            bytes.to_vec()
        };
        Some(PaintImage {
            name: format!("{name}-{kind}"),
            width: size.width,
            height: size.height,
            format,
            data,
            note: half.then(|| " The color PNG is clipped to sRGB. The project retains the linear color values.".into()),
        })
    };
    let color = match output_space {
        #[cfg(not(target_arch = "wasm32"))]
        Some(space) => {
            let image = images
                .get(&texture.image_handle)
                .ok_or("This object's paint is not ready yet.")?;
            mesh_color(format!("{name}-color"), image, space)?
        }
        _ => picture(&texture.image_handle, "color", Format::Color)
            .ok_or("This object's paint is not ready yet.")?,
    };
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
fn height_image(world: &World, entity: Entity, name: &str) -> Result<PaintImage, String> {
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
    // Scale in f64 so a tiny but valid height range cannot overflow the gain.
    let step = if most > 0.0 {
        32767.0 / f64::from(most)
    } else {
        0.0
    };
    let data = heights
        .iter()
        .flat_map(|h| (((f64::from(*h) * step).round() as i32 + 32768) as u16).to_be_bytes())
        .collect();
    let scale = world
        .get::<GlobalTransform>(entity)
        .map_or(1.0, |t| t.affine().matrix3.determinant().abs().cbrt());
    let reach = most * scale / painting::SURFACE_BRUSH_UNIT;
    let reach = if reach > 0.0 && reach < 0.001 {
        reach.to_string()
    } else {
        format!("{reach:.3}")
    };
    Ok(PaintImage {
        name: format!("{name}-height"),
        width,
        height,
        format: Format::Gray16,
        data,
        note: Some(format!(
            " In the height image middle gray (32768) is the surface. Values 1 and 65535 are {reach} cm below and above it at the current scale. Local height in metres = (value - 32768) * {most} / 32767."
        )),
    })
}

/// Letters and digits of an object's name, safe on every file system.
#[cfg(any(feature = "mesh_painting", test))]
fn file_name(name: &str) -> String {
    let mut clean = String::new();
    for c in name.chars().take(64) {
        let c = if c.is_alphanumeric() { c } else { '-' };
        clean.extend(c.to_lowercase());
        if clean.len() >= 200 {
            break;
        }
    }
    let clean = clean.trim_matches('-');
    if clean.is_empty() { "object" } else { clean }.to_owned()
}

/// Convert the straight display texture into associated linear RGB before
/// applying the primaries transform. Material channels never pass through here.
#[cfg(all(feature = "mesh_painting", not(target_arch = "wasm32")))]
fn mesh_color(name: String, image: &Image, space: ColorSpace) -> Result<PaintImage, String> {
    use bevy::render::render_resource::TextureFormat;
    let (width, height) = (image.width(), image.height());
    let bytes = image.data.as_deref().ok_or("Missing CPU paint image")?;
    let stride = match image.texture_descriptor.format {
        TextureFormat::Rgba16Float => 8,
        TextureFormat::Rgba8UnormSrgb => 4,
        _ => return Err("Unsupported painted color texture".into()),
    };
    if (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(stride))
        != Some(bytes.len())
    {
        return Err("Invalid painted color storage".into());
    }
    linear_image(name, width, height, space, |i| {
        let [r, g, b, a] = if stride == 8 {
            crate::paint_pixels::decode(bytes.as_chunks::<8>().0[i])
        } else {
            let [r, g, b, a] = bytes.as_chunks::<4>().0[i];
            let [r, g, b] = [r, g, b].map(painting::srgb::srgb_to_linear);
            [r, g, b, a as f32 / 255.]
        };
        [r * a, g * a, b * a, a]
    })
}

/// Encode from the linear paint snapshot without an intermediate display transform.
#[cfg(not(target_arch = "wasm32"))]
fn linear_image(
    name: String,
    width: u32,
    height: u32,
    space: ColorSpace,
    read: impl Fn(usize) -> [f32; 4] + Sync,
) -> Result<PaintImage, String> {
    use exr::prelude::{Encoding, Image as Exr, SpecificChannels, Vec2 as Point, WritableImage};
    let matrix = space.from_rec709();
    let size = (width as usize, height as usize);
    let channels = SpecificChannels::rgba(|p: Point<usize>| {
        let [r, g, b, a] = read(p.y() * size.0 + p.x());
        let rgb = matrix * Vec3::new(r, g, b);
        (rgb.x, rgb.y, rgb.z, a)
    });
    let mut image = Exr::from_encoded_channels(size, Encoding::SMALL_LOSSLESS, channels);
    image.attributes.chromaticities = Some(space.chromaticities());
    let mut data = std::io::Cursor::new(Vec::new());
    image
        .write()
        .to_buffered(&mut data)
        .map_err(|e| format!("Cannot encode painted color as EXR: {e}"))?;
    Ok(PaintImage {
        name,
        width,
        height,
        format: Format::Exr,
        data: data.into_inner(),
        note: None,
    })
}

impl PaintImage {
    fn extension(&self) -> &'static str {
        #[cfg(not(target_arch = "wasm32"))]
        if self.format == Format::Exr {
            return "exr";
        }
        "png"
    }

    /// A portable leaf name, without a folder.
    pub fn filename(&self) -> String {
        format!("{}.{}", self.name, self.extension())
    }

    pub fn write_png(&self, out: impl Write) -> std::io::Result<()> {
        let mut encoder = png::Encoder::new(out, self.width, self.height);
        let (color, depth) = self.format.png()?;
        encoder.set_color(color);
        encoder.set_depth(depth);
        if self.format == Format::Color {
            encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        }
        if let Some(note) = &self.note {
            encoder
                .add_text_chunk("Description".into(), note.trim().into())
                .map_err(std::io::Error::other)?;
        }
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer
            .write_image_data(&self.data)
            .and_then(|()| writer.finish())
            .map_err(std::io::Error::other)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[cfg(feature = "mesh_painting")]
    #[test]
    fn painted_exr_preserves_associated_hdr_and_primaries() {
        use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
        use exr::prelude::{ReadChannels, ReadLayers, read};
        let source = Image::new(
            Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            crate::paint_pixels::encode([4., -0.25, 0.5, 0.5]).to_vec(),
            TextureFormat::Rgba16Float,
            bevy::asset::RenderAssetUsages::default(),
        );
        for space in [
            ColorSpace::Rec709,
            ColorSpace::AcesCg,
            ColorSpace::Aces2065_1,
        ] {
            let image = mesh_color("paint".into(), &source, space).unwrap();
            assert_eq!(image.filename(), "paint.exr");
            let decoded = read()
                .no_deep_data()
                .largest_resolution_level()
                .all_channels()
                .first_valid_layer()
                .all_attributes()
                .from_buffered(std::io::Cursor::new(image.data))
                .unwrap();
            assert_eq!(
                decoded.attributes.chromaticities.unwrap().red,
                space.chromaticities().red
            );
            let rgb = space.from_rec709() * Vec3::new(2., -0.125, 0.25);
            for (name, expected) in [("A", 0.5), ("R", rgb.x), ("G", rgb.y), ("B", rgb.z)] {
                let channel = decoded
                    .layer_data
                    .channel_data
                    .list
                    .iter()
                    .find(|c| c.name.to_string() == name)
                    .unwrap();
                let exr::image::FlatSamples::F32(values) = &channel.sample_data else {
                    panic!("Expected full precision {name}");
                };
                assert!((values[0] - expected).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn paint_png_marks_color_only_as_srgb() {
        for format in [Format::Color, Format::Values] {
            let image = PaintImage {
                name: "map".into(),
                width: 1,
                height: 1,
                format,
                data: vec![12, 34, 56, 78],
                note: None,
            };
            let mut bytes = Vec::new();
            image.write_png(&mut bytes).unwrap();
            let reader = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .unwrap();
            assert_eq!(reader.info().srgb.is_some(), format == Format::Color);
        }
    }

    #[test]
    fn exported_images_read_back_and_never_replace_a_file() {
        let folder = std::env::temp_dir().join(format!(
            "pentimento-export-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let picture = PaintImage {
            name: file_name("My Cube / 2"),
            width: 2,
            height: 1,
            format: Format::Color,
            data: vec![255, 0, 10, 255, 1, 2, 3, 128],
            note: None,
        };
        assert_eq!(picture.name, "my-cube---2");
        for expected in ["my-cube---2.png", "my-cube---2-2.png"] {
            let path = publish(std::slice::from_ref(&picture), &folder, None)
                .unwrap()
                .pop()
                .unwrap();
            assert_eq!(path.file_name().unwrap(), expected);
            let file = std::io::BufReader::new(std::fs::File::open(&path).unwrap());
            let mut reader = png::Decoder::new(file).read_info().unwrap();
            let mut data = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut data).unwrap();
            assert_eq!((info.width, info.height), (2, 1));
            assert_eq!(data, picture.data);
        }
        let primary = folder.join(picture.filename());
        let staged = folder.join("secondary.png");
        let original = std::fs::read(&primary).unwrap();
        let broken = PaintImage {
            data: vec![1],
            ..picture
        };
        let secondary = PaintImage {
            name: "secondary".into(),
            width: 1,
            height: 1,
            format: Format::Color,
            data: vec![0; 4],
            note: None,
        };
        let error =
            publish(&[broken, secondary], &folder, Some(vec![primary.clone()])).unwrap_err();
        assert!(error.message.contains("Cannot write"), "{error:?}");
        assert!(!staged.exists());
        assert_eq!(std::fs::read(&primary).unwrap(), original);
        assert_eq!(folder.read_dir().unwrap().count(), 2);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
