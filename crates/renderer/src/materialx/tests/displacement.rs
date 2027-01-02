use super::*;
use crate::{Job, Lights, Material, Mesh, RenderDevice, RenderSettings, Renderer, Scene};

fn renderer(uv: bool) -> Renderer {
    let mesh = Mesh {
        id: 7,
        positions: vec![[-2., -2., 0.], [2., -2., 0.], [0., 2., 0.]],
        indices: vec![0, 1, 2],
        uvs: if uv {
            vec![[0., 0.], [1., 0.], [0.5, 1.]]
        } else {
            Vec::new()
        },
        ..Default::default()
    };
    let scene = Scene {
        meshes: vec![mesh],
        materials: vec![Material {
            unlit: true,
            base_color: [0., 1., 0., 1.],
            ..Default::default()
        }],
        textures: Vec::new(),
    };
    Renderer::new(scene, Lights::default()).unwrap()
}

fn document(nodes: &str) -> String {
    format!(
        r#"<materialx version="1.39">
      {nodes}
      <position name="world" type="vector3"><input name="space" type="string" value="world"/></position>
      <extract name="z" type="float"><input name="in" type="vector3" nodename="world"/><input name="index" type="integer" value="2"/></extract>
      <surface_unlit name="red" type="surfaceshader">
        <input name="emission" type="float" nodename="z"/>
        <input name="emission_color" type="color3" value="1,0,0"/>
      </surface_unlit>
      <surfacematerial name="paint" type="material">
        <input name="surfaceshader" type="surfaceshader" nodename="red"/>
        <input name="displacementshader" type="displacementshader" nodename="offset"/>
      </surfacematerial>
    </materialx>"#
    )
}

fn bind(renderer: &mut Renderer, nodes: &str) -> Result<(), String> {
    let graph = MaterialX::parse(&document(nodes), None)?;
    renderer.set_materials([(7, graph)].into())
}

const LIFT: &str = r#"<displacement name="offset" type="displacementshader">
    <input name="displacement" type="float" value="0.25"/>
    <input name="scale" type="float" value="2"/>
</displacement>"#;
const MOVE: &str = r#"<displacement name="offset" type="displacementshader">
    <input name="displacement" type="vector3" value="10,0,0.25"/>
</displacement>"#;

fn job(device: RenderDevice) -> Job {
    Job {
        device,
        settings: RenderSettings {
            width: 1,
            height: 1,
            eye: [0., 0., 2.],
            samples: 1,
            bounces: 0,
            transparent: true,
            denoise: false,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn check_rebinding(device: RenderDevice) {
    let mut renderer = renderer(true);
    let check = |renderer: &mut Renderer, expected: [f32; 4]| {
        let frame = renderer.render(&job(device), |_, _| true).unwrap().unwrap();
        let rgba = Vec4::from(frame.pixels().next().unwrap());
        assert!(
            rgba.abs_diff_eq(Vec4::from(expected), 1e-5),
            "{} returned {rgba:?}",
            frame.report.device
        );
        frame.report.device
    };
    let original = [0., 1., 0., 1.];
    let lifted = [0.5, 0., 0., 1.];
    let adapter = check(&mut renderer, original);
    bind(&mut renderer, LIFT).unwrap();
    check(&mut renderer, lifted);
    bind(&mut renderer, LIFT).unwrap();
    check(&mut renderer, lifted);
    let invalid = r#"<displacement name="offset" type="displacementshader">
        <input name="displacement" type="vector3" nodename="world"/>
        <input name="scale" type="float" value="-1"/>
    </displacement>"#;
    assert!(
        bind(&mut renderer, invalid)
            .unwrap_err()
            .contains("collapsed")
    );
    check(&mut renderer, lifted);
    bind(&mut renderer, MOVE).unwrap();
    check(&mut renderer, [0.; 4]);
    let hit = renderer
        .studio
        .hit(Vec3::new(10., 0., 2.), -Vec3::Z, 3., 0.)
        .unwrap();
    assert!((hit.position.z - 0.25).abs() < 1e-6);
    renderer.set_materials(Default::default()).unwrap();
    assert!(!renderer.has_displacement());
    check(&mut renderer, original);
    eprintln!("MaterialX displacement, rollback and removal verified on {adapter}");
}

#[test]
fn cpu_binding_rebuilds_both_acceleration_levels_and_preserves_state_on_error() {
    check_rebinding(RenderDevice::Cpu);
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires an available hardware adapter"]
fn gpu_reuploads_displaced_geometry_and_restores_originals() {
    check_rebinding(RenderDevice::Gpu);
}

#[test]
fn progress_and_normal_queries_see_displaced_geometry() {
    let mut renderer = renderer(true);
    bind(&mut renderer, LIFT).unwrap();
    {
        let mut run = renderer
            .progressive(&job(RenderDevice::Cpu), "lift:0.5")
            .unwrap();
        assert!(run.advance(1, |_| true).unwrap());
        let preview = run.preview().unwrap();
        assert_eq!(preview.pixels().next().unwrap(), [0.5, 0., 0., 1.]);
    }
    let slope = r#"
      <texcoord name="uv" type="vector2"/>
      <extract name="u" type="float"><input name="in" type="vector2" nodename="uv"/></extract>
      <displacement name="offset" type="displacementshader">
        <input name="displacement" type="float" nodename="u"/>
        <input name="scale" type="float" value="4"/>
      </displacement>"#;
    bind(&mut renderer, slope).unwrap();
    let hit = renderer
        .studio
        .hit(Vec3::new(0., 0., 6.), -Vec3::Z, 10., 0.)
        .unwrap();
    assert!((hit.position.z - 2.).abs() < 1e-6);
    assert!(
        hit.normal
            .abs_diff_eq(Vec3::new(-1., 0., 1.).normalize(), 1e-5)
    );
    assert_eq!(
        renderer.studio.objects[0].surface.render_corners(0),
        [0, 1, 2]
    );
}

#[test]
fn scalar_needs_no_uv_and_temporal_displacement_is_rejected() {
    let mut renderer = renderer(false);
    bind(&mut renderer, LIFT).unwrap();
    assert!(bind(&mut renderer, MOVE).unwrap_err().contains("UV"));
    let animated = format!(
        r#"<time name="t" type="float"/>{}"#,
        LIFT.replace(r#"value="0.25""#, r#"nodename="t""#)
    );
    assert!(
        bind(&mut renderer, &animated)
            .unwrap_err()
            .contains("static")
    );
    assert!(renderer.has_displacement());
}
