//! Render once or serve a prepared project over the headless agent protocol.
use pentimento_renderer::{MaterialImage, ToneMapping, agent::Session};
use pentimento_scene::{MaterialX, RenderDevice, RenderOptions};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

const USAGE: &str = "Usage: pentimento-render PROJECT OUTPUT.png|OUTPUT.exr [options]
       pentimento-render PROJECT --serve [options]
  --serve                  Keep a project loaded for JSON Lines over stdin/stdout
  --device cpu|gpu         GPU computes intersections, CPU handles shading
  --working-space rec709|acescg            Default acescg for saved projects
  --output-space rec709|acescg|aces2065-1  Linear EXR primaries
  --tone none|neutral|aces|agx|filmic|reinhard  PNG curve
  --exposure-stops EV      PNG compensation relative to saved exposure
  --size WIDTH HEIGHT      Override the saved pixel dimensions
  --samples COUNT          Maximum paths per pixel
  --noise FRACTION         Adaptive sampling after 16 paths per pixel
  --bounces COUNT          Additional interactions after the primary ray
  --seed NUMBER            Deterministic random seed
  --transparent | --opaque
  --seconds TIME           Clip, light pattern and shader time
  --clip ID NAME           Sample a named animation on a project object
  --passes                 Write extra EXR channels
  --denoise                Edge-aware filtering of beauty
  --material ID FILE.mtlx  Replace a project object's material for this shot
  --named-material ID NAME FILE.mtlx
  --image KEY FILE         Bind a MaterialX filename to a local image
Existing outputs are protected. Materials and images may be repeated for distinct IDs and keys.";

fn value(args: &mut impl Iterator<Item = OsString>) -> Result<OsString, String> {
    args.next()
        .ok_or_else(|| format!("Missing argument. {USAGE}"))
}

fn text(args: &mut impl Iterator<Item = OsString>) -> Result<String, String> {
    value(args)?
        .into_string()
        .map_err(|_| "Expected a UTF-8 option value".into())
}

fn number<T: std::str::FromStr>(args: &mut impl Iterator<Item = OsString>) -> Result<T, String> {
    text(args)?
        .parse()
        .map_err(|_| "Invalid numeric argument".into())
}

fn read_xml(path: &Path) -> Result<String, String> {
    let mut xml = String::new();
    let file = File::open(path).map_err(|e| format!("Cannot open MaterialX document: {e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("Expected a regular MaterialX file".into());
    }
    file.take(MaterialX::MAX_XML_BYTES as u64 + 1)
        .read_to_string(&mut xml)
        .map_err(|e| format!("Cannot read MaterialX document: {e}"))?;
    Ok(xml)
}

fn read_image(path: &Path) -> Result<MaterialImage, String> {
    let file = File::open(path).map_err(|e| format!("Cannot open texture: {e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("Expected a regular texture file".into());
    }
    // Read once so profile and pixels come from the same source.
    let size = usize::try_from(meta.len()).map_err(|_| "Texture file is too large")?;
    painting::memory::room_for(meta.len()).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|e| format!("Cannot allocate texture: {e}"))?;
    file.take(meta.len())
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    reader.limits(limits);
    let pixels = reader
        .decode()
        .map_err(|e| format!("Cannot decode texture: {e}"))?;
    painting::memory::room_for(u64::from(pixels.width()) * u64::from(pixels.height()) * 16)
        .map_err(|e| e.to_string())?;
    Ok(MaterialImage::from_file(Arc::new(pixels), &bytes))
}

fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), String> {
    let project = value(&mut args)?;
    if project == "--help" || project == "-h" {
        println!("{USAGE}");
        return Ok(());
    }
    let output = value(&mut args)?;
    let mut options = RenderOptions::default();
    let mut images = HashMap::new();
    let mut graphs = Vec::new();
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--working-space") => options.working_space = text(&mut args)?.parse()?,
            Some("--output-space") => options.output_space = text(&mut args)?.parse()?,
            Some("--tone") => {
                options.tone = Some(match text(&mut args)?.as_str() {
                    "none" => ToneMapping::None,
                    "neutral" => ToneMapping::Neutral,
                    "aces" => ToneMapping::Aces,
                    "agx" => ToneMapping::AgX,
                    "filmic" => ToneMapping::Filmic,
                    "reinhard" => ToneMapping::Reinhard,
                    _ => return Err("Unknown PNG tone curve".into()),
                })
            }
            Some("--exposure-stops") => options.exposure_stops = number(&mut args)?,
            Some("--device") => {
                options.device = match text(&mut args)?.as_str() {
                    "cpu" => RenderDevice::Cpu,
                    "gpu" => RenderDevice::Gpu,
                    _ => return Err("Choose --device cpu or --device gpu".into()),
                }
            }
            Some("--size") => options.size = Some([number(&mut args)?, number(&mut args)?]),
            Some("--samples") => options.samples = Some(number(&mut args)?),
            Some("--seed") => options.seed = Some(number(&mut args)?),
            Some("--bounces") => options.bounces = Some(number(&mut args)?),
            Some("--noise") => options.noise_threshold = Some(number(&mut args)?),
            Some("--seconds") => options.seconds = number(&mut args)?,
            Some("--clip") => {
                let id = number(&mut args)?;
                if options.clips.insert(id, text(&mut args)?).is_some() {
                    return Err(format!("Object {id} was assigned multiple clips"));
                }
            }
            Some("--transparent") => options.transparent = Some(true),
            Some("--opaque") => options.transparent = Some(false),
            Some("--passes") => options.passes = true,
            Some("--denoise") => options.denoise = true,
            Some("--material" | "--named-material") => {
                let id = number(&mut args)?;
                let name = (flag == "--named-material")
                    .then(|| text(&mut args))
                    .transpose()?;
                graphs.push((id, name, PathBuf::from(value(&mut args)?)));
            }
            Some("--image") => {
                let key = text(&mut args)?;
                if images.contains_key(&key) {
                    return Err("Duplicate MaterialX image key".into());
                }
                let image = read_image(Path::new(&value(&mut args)?))?;
                images.insert(key, image);
            }
            _ => return Err(format!("Unknown option {flag:?}. {USAGE}")),
        }
    }
    for (id, name, path) in graphs {
        let graph = MaterialX::with_managed_images(&read_xml(&path)?, name.as_deref(), &images)?;
        if options.materials.insert(id, graph).is_some() {
            return Err(format!("Object {id} was assigned multiple materials"));
        }
    }
    if output == "--serve" {
        let (renderer, defaults) = options.prepare_file(Path::new(&project))?;
        return Session::from_renderer(renderer, defaults)
            .with_managed_images(images)
            .serve(std::io::stdin().lock(), std::io::stdout().lock())
            .map_err(|e| format!("Agent transport failed: {e}"));
    }
    let output = std::path::absolute(output).map_err(|e| e.to_string())?;
    let mut last = 0;
    let report = options
        .render_file(Path::new(&project), &output, |rows, total| {
            let percent = rows * 100 / total;
            if percent >= last + 5 {
                eprintln!("{percent}%");
                last = percent;
            }
            true
        })?
        .ok_or("Rendering cancelled")?;
    println!(
        "{} × {} on {} · {} paths · {} working · {} output · {}",
        report.size[0],
        report.size[1],
        report.device,
        report.paths,
        report.working_space,
        report.output_space,
        output.display()
    );
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run(std::env::args_os().skip(1)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
