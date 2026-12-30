//! Render two shots in memory using the same mesh and acceleration structure.
use pentimento_renderer::{
    ColorSpace, Job, Lights, Material, Mesh, OutputFormat, RenderSettings, Renderer, Scene,
};

fn main() -> Result<(), String> {
    let triangle = Mesh {
        id: 7,
        positions: vec![[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]],
        indices: vec![0, 1, 2],
        ..Mesh::default()
    };
    let scene = Scene {
        meshes: vec![triangle],
        materials: vec![Material {
            base_color: [0.8, 0.2, 0.04, 1.],
            ..Material::default()
        }],
        ..Scene::default()
    };
    let mut renderer = Renderer::with_space(scene, Lights::default(), ColorSpace::AcesCg)?;
    let mut shot = Job {
        settings: RenderSettings {
            width: 128,
            height: 96,
            samples: 4,
            eye: [0., 0., 4.],
            transparent: true,
            ..RenderSettings::default()
        },
        output_space: ColorSpace::AcesCg,
        ..Job::default()
    };
    for x in [0., 2.] {
        shot.settings.eye[0] = x;
        let Some(frame) = renderer.render(&shot, |_, _| true)? else {
            break;
        };
        let coverage: f32 = frame.pixels().map(|rgba| rgba[3]).sum();
        let exr = frame.encode(OutputFormat::Exr)?;
        println!(
            "{} paths, {:.1}% coverage, {} EXR bytes",
            frame.report.paths,
            100. * coverage / frame.pixels().len() as f32,
            exr.len()
        );
    }
    Ok(())
}
