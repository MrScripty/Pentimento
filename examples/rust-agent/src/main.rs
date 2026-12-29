//! A separate application using only Pentimento's public Rust API.
use pentimento_scene::agent::{
    BrushSample, Command, Edit, LayerEdit, Outcome, PrimitiveType, RenderSettings, SculptAction,
    SculptBrush, SculptSample, SculptStroke, Session, UvStroke,
};
use std::{env, error::Error, fs, path::Path, process};
type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn run(editor: &mut Session, command: Command) -> Result<Outcome> {
    let revision = editor.revision();
    Ok(editor.execute(Some(&revision), command, |_, _| true)?)
}

fn edit(editor: &mut Session, edits: Vec<Edit>) -> Result<()> {
    run(
        editor,
        Command::Edit {
            edits,
            dry_run: false,
        },
    )?;
    Ok(())
}

fn preview(editor: &mut Session, path: &Path) -> Result<()> {
    let settings = RenderSettings {
        width: 168,
        height: 144,
        samples: 6,
        seed: 37,
        ..Default::default()
    };
    run(
        editor,
        Command::Render {
            path: path.into(),
            replace: vec![],
            settings,
        },
    )?;
    Ok(())
}

fn create(folder: &Path) -> Result<()> {
    let mut editor = Session::default();
    let add = Edit::Add {
        kind: PrimitiveType::Sphere,
        name: "Seed".into(),
        position: [0.; 3],
    };
    let Outcome::Planned(plan) = run(
        &mut editor,
        Command::Edit {
            edits: vec![add.clone()],
            dry_run: true,
        },
    )?
    else {
        return Err("Expected a dry run".into());
    };
    assert!(editor.inspect().objects.is_empty());
    edit(&mut editor, vec![add])?;
    let id = editor.inspect().objects[0].id.clone();
    assert_eq!(plan.objects[0].id, id);
    let stroke = SculptStroke {
        brush: SculptBrush {
            radius: 0.26,
            strength: 0.5,
            ..SculptBrush::inflate()
        },
        samples: vec![SculptSample {
            position: [0., 0., 0.5],
            normal: [0., 0., 1.],
            pressure: 1.,
            timestamp_ms: 0,
        }],
        ..Default::default()
    };
    let paint = UvStroke {
        samples: [[0.02, 0.47], [0.5, 0.55], [0.98, 0.47]]
            .map(|uv| BrushSample { uv, pressure: 1. })
            .into(),
        radius: 8.,
        rgba: [1., 0.17, 0.015, 1.],
        roughness: Some(0.22),
        ..Default::default()
    };
    edit(
        &mut editor,
        vec![
            Edit::SculptTools {
                id: id.clone(),
                edits: vec![SculptAction::Stroke {
                    stroke: Box::new(stroke),
                }],
            },
            Edit::Material {
                id: id.clone(),
                srgb: [0.15, 0.38, 0.75],
                roughness: 0.55,
                metallic: 0.1,
            },
            Edit::Layers {
                id: id.clone(),
                size: Some([128, 128]),
                edits: vec![
                    LayerEdit::Rename {
                        layer: 0,
                        name: "Ribbon".into(),
                    },
                    LayerEdit::Stroke { stroke: paint },
                ],
            },
            Edit::PointLight {
                position: [1., 2., 3.],
                srgb: [1., 0.95, 0.85],
                lumens: 480.,
            },
        ],
    )?;
    preview(&mut editor, &folder.join("preview.png"))?;
    run(&mut editor, Command::Undo)?;
    assert!(!editor.inspect().objects[0].sculpted);
    run(&mut editor, Command::Redo)?;
    assert!(editor.inspect().objects[0].sculpted);
    run(
        &mut editor,
        Command::Save {
            path: folder.join("seed.pentimento"),
        },
    )?;
    assert!(!editor.unsaved());
    Ok(())
}

fn resume(folder: &Path) -> Result<()> {
    let mut editor = Session::default();
    run(
        &mut editor,
        Command::Open {
            path: folder.join("seed.pentimento"),
            discard_unsaved: false,
        },
    )?;
    let scene = editor.inspect();
    let object = scene.objects.first().ok_or("Empty project")?;
    assert!(object.sculpted && object.paint_size == Some([128, 128]));
    assert_eq!(scene.lights, 1);
    let saved = folder.join("reopened.png");
    preview(&mut editor, &saved)?;
    assert_eq!(fs::read(folder.join("preview.png"))?, fs::read(&saved)?);
    edit(
        &mut editor,
        vec![Edit::Rename {
            id: object.id.clone(),
            name: "Painted seed".into(),
        }],
    )?;
    run(
        &mut editor,
        Command::Save {
            path: folder.join("revised.pentimento"),
        },
    )?;
    let model = folder.join("seed.glb");
    run(
        &mut editor,
        Command::Export {
            path: model.clone(),
            replace: vec![],
        },
    )?;
    assert!(fs::read(model)?.starts_with(b"glTF"));
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let folder = args.next().ok_or("Supply a new output directory")?;
    if let Some(flag) = args.next() {
        if flag != "--resume" || args.next().is_some() {
            return Err("Unexpected argument".into());
        }
        return resume(Path::new(&folder));
    }
    fs::create_dir(&folder)?;
    let folder = fs::canonicalize(folder)?;
    create(&folder)?;
    let status = process::Command::new(env::current_exe()?)
        .arg(&folder)
        .arg("--resume")
        .status()?;
    if !status.success() {
        return Err("Second process failed to resume the project".into());
    }
    println!(
        "Two processes rendered identical previews. Artwork saved in {}",
        folder.display()
    );
    Ok(())
}
