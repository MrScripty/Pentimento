//! Draw material graphs, to judge them by eye:
//! `cargo run -p painting --example material_pictures -- <graphs> <pictures> [pixels]`.
//! `graphs` is a folder of JSON files; every picture is written as PPM.
use painting::procedural::{MaterialGraph, Preview, Program};
use std::path::PathBuf;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args_os().skip(1);
    let graphs = PathBuf::from(arguments.next().ok_or("name a folder of graphs")?);
    let pictures = PathBuf::from(arguments.next().ok_or("name a folder for the pictures")?);
    let pixels: u32 = match arguments.next() {
        Some(text) => text.to_string_lossy().parse()?,
        None => 256,
    };
    let preview = Preview::new(pixels, 0.5);
    let mut files: Vec<_> = std::fs::read_dir(graphs)?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    for path in files {
        let graph: MaterialGraph = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
        let program = Program::material(&graph)?;
        // The first picture also learns about the shape.
        let first = Instant::now();
        preview.material(&program);
        let first = first.elapsed();
        let again = Instant::now();
        let picture = preview.material(&program);
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        println!("{name}: {first:.1?}, then {:.1?}", again.elapsed());
        let mut file = format!("P6 {pixels} {pixels} 255\n").into_bytes();
        for pixel in picture.as_chunks::<4>().0 {
            // On a dark grey ground, as in the interface.
            let over = |c: u8| {
                let a = u32::from(pixel[3]);
                ((u32::from(c) * a + 40 * (255 - a)) / 255) as u8
            };
            file.extend([over(pixel[0]), over(pixel[1]), over(pixel[2])]);
        }
        std::fs::write(pictures.join(format!("{name}.ppm")), file)?;
    }
    Ok(())
}
