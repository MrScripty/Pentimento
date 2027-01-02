use super::*;
use glam::Affine3A;
use image::Rgba;

pub(super) fn sample(graph: &MaterialX, u: f32) -> Hit {
    sample_in(graph, u, ColorSpace::Rec709)
}

pub(super) fn sample_in(graph: &MaterialX, u: f32, working_space: ColorSpace) -> Hit {
    let object = Geometry {
        fog: false,
        density: None,
        later_frames: Vec::new(),
        later_normals: Vec::new(),
        name: "material probe".into(),
        index: 0,
        id: 0,
        materialx: None,
        material: 0,
        seconds: 0.25,
        world_from_local: Affine3A::from_translation(Vec3::X),
        surface: painting::RayMesh::new(
            vec![Vec3::X, Vec3::X * 2., Vec3::X + Vec3::Y],
            vec![[0, 1, 2]],
            vec![[0., 0.], [1., 0.], [0., 1.]],
        )
        .unwrap()
        .into(),
        normals: vec![Vec3::Z; 3].into(),
        colors: Default::default(),
    };
    let point = SurfacePoint {
        face: 0,
        barycentric: Vec3::new(0.875 - u, u, 0.125),
        position: Vec3::new(1. + u, 0.125, 0.),
    };
    graph.hit(&object, (&point, 0.), Vec3::Z, true, working_space, Vec3::Z)
}

#[test]
fn named_graph_outputs_and_interface_inputs_reach_the_hit() {
    let xml = r#"<materialx version="1.39">
        <nodegraph name="NG">
            <input name="red" type="color3" value="1,0,0"/>
            <checkerboard name="tile" type="color3">
                <input name="color1" type="color3" interfacename="red"/>
                <input name="uvtiling" type="vector2" value="2,2"/>
            </checkerboard>
            <multiply name="tint" type="color3">
                <input name="in1" type="color3" nodename="tile"/>
                <input name="in2" type="float" value="0.4"/>
            </multiply>
            <output name="appearance" type="color3" nodename="tint"/>
        </nodegraph>
        <standard_surface name="shader" type="surfaceshader">
            <input name="base_color" type="color3" nodegraph="NG" output="appearance"/>
            <input name="emission_color" type="color3" nodegraph="NG" output="appearance"/>
            <input name="emission" type="float" value="4"/>
            <input name="coat_roughness" type="float" value="0.24"/>
            <input name="transmission_color" type="color3" value="0.7,0.1,0.1"/>
            <input name="specular" type="float" value="0.5"/>
        </standard_surface>
        <surfacematerial name="finish" type="material">
            <input name="surfaceshader" type="surfaceshader" nodename="shader"/>
        </surfacematerial>
        <surfacematerial name="unselected" type="material"/>
    </materialx>"#;
    assert_eq!(
        MaterialX::parse(xml, None).err().as_deref(),
        Some("MaterialX: select one of multiple materials by name")
    );
    let graph = MaterialX::parse(xml, Some("finish")).unwrap();
    assert!(graph.requires_uv() && graph.can_emit());
    let even = sample(&graph, 0.25);
    assert_eq!(even.color, Vec3::ZERO);
    let odd = sample(&graph, 0.75);
    assert_eq!(odd.color, Vec3::X * 0.4);
    assert_eq!(odd.emission, Vec3::X * 1.6);
    assert_eq!(odd.transmission_color, Vec3::new(0.7, 0.1, 0.1));
    assert_eq!(odd.coat_roughness, 0.24);
    assert!(odd.dielectric_f0.abs_diff_eq(Vec3::splat(0.02), 1e-6));
}

#[test]
fn sample_geometry_time_and_named_channels() {
    let xml = r#"<materialx version="1.38">
        <position name="pos" type="vector3"/>
        <separate3 name="split" type="multioutput">
            <input name="in" type="vector3" nodename="pos"/>
        </separate3>
        <time name="t" type="float"/>
        <combine3 name="rgb" type="color3">
            <input name="in1" type="float" nodename="split" output="outx"/>
            <input name="in2" type="float" nodename="split" output="outy"/>
            <input name="in3" type="float" nodename="t"/>
        </combine3>
        <surface_unlit name="ss" type="surfaceshader">
            <input name="emission_color" type="color3" nodename="rgb"/>
        </surface_unlit>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    assert!(!graph.requires_uv());
    let hit = sample(&graph, 0.625);
    assert!(hit.unlit);
    assert_eq!(hit.emission, Vec3::new(0.625, 0.125, 0.25));
}

#[test]
fn images_require_explicit_binding_and_filter_in_linear_space() {
    let xml = r#"<materialx version="1.39">
        <image name="tex" type="color3" fileprefix="textures/">
            <input name="file" type="filename" value="wood.png" colorspace="srgb_texture"/>
        </image>
        <standard_surface name="ss" type="surfaceshader">
            <input name="base_color" type="color3" nodename="tex"/>
        </standard_surface>
    </materialx>"#;
    assert_eq!(
        MaterialX::parse(xml, None).err().as_deref(),
        Some("MaterialX: node 'tex': missing or empty image 'textures/wood.png'")
    );
    let texture = image::RgbaImage::from_fn(2, 1, |x, _| {
        if x == 0 {
            Rgba([128, 0, 0, 255])
        } else {
            Rgba([0, 255, 0, 255])
        }
    });
    let images = HashMap::from([("textures/wood.png".into(), Arc::new(texture.into()))]);
    let graph = MaterialX::with_images(xml, None, &images).unwrap();
    drop(images);
    assert!(graph.requires_uv());
    assert!(!graph.can_emit());
    let expected = Vec3::new(0.10793, 0.5, 0.);
    assert!(sample(&graph, 0.5).color.abs_diff_eq(expected, 1e-5));
    assert!(sample(&graph, 0.).color.abs_diff_eq(expected, 1e-5));
    let xml = xml
        .replace("srgb_texture", "lin_rec709")
        .replace("base_color", "emission_color")
        .replace(
            "</standard_surface>",
            r#"<input name="emission" type="float" value="1"/></standard_surface>"#,
        );
    let source = image::Rgb32FImage::from_pixel(1, 1, image::Rgb([5., 10., 0.00001]));
    let images = HashMap::from([("textures/wood.png".into(), Arc::new(source.into()))]);
    let graph = MaterialX::with_images(&xml, None, &images).unwrap();
    assert_eq!(sample(&graph, 0.5).emission, Vec3::new(5., 10., 0.00001));
}

#[test]
fn invalid_or_unsupported_graphs_never_become_default_materials() {
    let xml = r#"<materialx version="1.39">
        <add name="a" type="color3">
            <input name="in1" type="color3" value="0,0,0"/>
        </add>
        <standard_surface name="ss" type="surfaceshader">
            <input name="base_color" type="color3" nodename="a"/>
        </standard_surface>
    </materialx>"#;
    MaterialX::parse(xml, None).unwrap();
    for (from, to, expected) in [
        ("value=\"0,0,0\"", "nodename=\"a\"", "cycle at 'a'"),
        (
            "nodename=\"a\"",
            "nodename=\"gone\"",
            "unresolved name 'gone'",
        ),
        (
            "name=\"base_color\"",
            "name=\"custom\"",
            "unsupported standard_surface input 'custom'",
        ),
        ("0,0,0", "0,NaN,0", "node 'a': invalid numeric literal"),
        (
            "type=\"color3\" nodename",
            "type=\"float\" nodename",
            "type mismatch on connection to 'base_color'",
        ),
        ("name=\"ss\"", "name=\"a\"", "duplicate name 'a'"),
        (
            "1.39",
            "1.37",
            "unsupported document version (expected 1.38 or 1.39)",
        ),
        (
            "add",
            "custom",
            "node 'a': unsupported node or result type 'custom'",
        ),
    ] {
        let bad = xml.replace(from, to);
        assert_eq!(
            MaterialX::parse(&bad, None).err(),
            Some(format!("MaterialX: {expected}"))
        );
    }
}

#[test]
fn long_chains_are_bounded_without_recursing() {
    let mut xml = String::from(r#"<materialx version="1.39"><constant name="v0" type="float"/>"#);
    for i in 1..=512 {
        xml.push_str(&format!(
            r#"<sin name="v{i}" type="float"><input name="in" type="float" nodename="v{}"/></sin>"#,
            i - 1
        ));
    }
    xml.push_str(r#"<standard_surface name="ss" type="surfaceshader"><input name="base" type="float" nodename="v512"/></standard_surface></materialx>"#);
    assert_eq!(
        MaterialX::parse(&xml, None).err().as_deref(),
        Some("MaterialX: node 'v512': surface exceeds 512 registers")
    );
}

#[test]
fn custom_instances_bind_defaults_and_inputs_independently() {
    let xml = r#"<materialx version="1.39">
      <nodedef name="ND_tint" node="tint">
        <input name="strength" type="float" value="0.25"/>
        <output name="out" type="color3"/>
      </nodedef>
      <nodegraph name="NG_tint" nodedef="ND_tint">
        <multiply name="scale" type="color3">
          <input name="in1" type="color3" value="1,0.5,0"/>
          <input name="in2" type="float" interfacename="strength"/>
        </multiply>
        <output name="out" type="color3" nodename="scale"/>
      </nodegraph>
      <nodedef name="ND_lamp" node="lamp">
        <input name="albedo" type="color3" value="0,0,0"/>
        <input name="lit" type="color3" value="0,0,0"/>
        <output name="out" type="surfaceshader"/>
      </nodedef>
      <nodegraph name="NG_lamp" nodedef="ND_lamp">
        <standard_surface name="lamp_shader" type="surfaceshader">
          <input name="base_color" type="color3" interfacename="albedo"/>
          <input name="emission_color" type="color3" interfacename="lit"/>
          <input name="emission" type="float" value="1"/>
        </standard_surface>
        <output name="out" type="surfaceshader" nodename="lamp_shader"/>
      </nodegraph>
      <tint name="dim" type="color3"/>
      <ramplr name="amount" type="float">
        <input name="valuer" type="float" value="1"/>
      </ramplr>
      <tint name="bright" type="color3" nodedef="ND_tint">
        <input name="strength" type="float" nodename="amount"/>
      </tint>
      <lamp name="shade" type="surfaceshader">
        <input name="albedo" type="color3" nodename="dim"/>
        <input name="lit" type="color3" nodename="bright"/>
      </lamp>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    let hit = sample(&graph, 0.75);
    assert_eq!(hit.color, Vec3::new(0.25, 0.125, 0.));
    assert_eq!(hit.emission, Vec3::new(0.75, 0.375, 0.));
    let recursive = xml
        .replace(
            r#"<multiply name="scale" type="color3">"#,
            r#"<tint name="scale" type="color3">"#,
        )
        .replace("</multiply>", "</tint>");
    assert_eq!(
        MaterialX::parse(&recursive, None).err().as_deref(),
        Some("MaterialX: recursive nodedef implementation")
    );
}

#[test]
fn hue_rotation_range_and_channel_composition_use_graph_conventions() {
    let xml = r#"<materialx version="1.39">
        <hsvadjust name="shift" type="color3">
            <input name="in" type="color3" value="1,0,0"/>
            <input name="amount" type="vector3" value="0.33333334,1,1"/>
        </hsvadjust>
        <combine2 name="rgba" type="color4">
            <input name="in1" type="color3" nodename="shift"/>
            <input name="in2" type="float" value="0.25"/>
        </combine2>
        <premult name="scaled" type="color4">
            <input name="in" type="color4" nodename="rgba"/>
        </premult>
        <convert name="rgb" type="color3">
            <input name="in" type="color4" nodename="scaled"/>
        </convert>
        <range name="curve" type="color3">
            <input name="in" type="color3" nodename="rgb"/>
            <input name="gamma" type="color3" value="2,2,2"/>
            <input name="doclamp" type="boolean" value="true"/>
        </range>
        <rotate2d name="rot" type="vector2">
            <input name="in" type="vector2" value="0,1"/>
            <input name="amount" type="float" value="90"/>
        </rotate2d>
        <extract name="first" type="float">
            <input name="in" type="vector2" nodename="rot"/>
            <input name="index" type="integer" value="0"/>
        </extract>
        <atan2 name="phase" type="float">
            <input name="iny" type="float" nodename="first"/>
            <input name="inx" type="float" value="1"/>
        </atan2>
        <standard_surface name="shader" type="surfaceshader">
            <input name="base_color" type="color3" nodename="curve"/>
            <input name="specular_roughness" type="float" nodename="phase"/>
        </standard_surface>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    let hit = sample(&graph, 0.25);
    assert!(hit.color.abs_diff_eq(Vec3::Y * 0.5, 1e-5));
    assert!((hit.roughness - std::f32::consts::FRAC_PI_4).abs() < 1e-5);
}

#[test]
fn extreme_graph_inputs_do_not_poison_the_hit() {
    let xml = r#"<materialx version="1.39">
        <fractal3d name="noise" type="color3">
            <input name="position" type="vector3" value="3e38,-3e38,1e30"/>
            <input name="octaves" type="integer" value="16"/>
            <input name="lacunarity" type="float" value="3e38"/>
        </fractal3d>
        <divide name="singular" type="float">
            <input name="in1" type="float" value="1"/>
            <input name="in2" type="float" value="0"/>
        </divide>
        <standard_surface name="shader" type="surfaceshader">
            <input name="base_color" type="color3" nodename="noise"/>
            <input name="specular_roughness" type="float" nodename="singular"/>
        </standard_surface>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    let hit = sample(&graph, 0.25);
    assert!(hit.color.is_finite());
    assert_eq!(hit.roughness, 0.);
    let bad = xml.replace("value=\"16\"", "value=\"17\"");
    assert_eq!(
        MaterialX::parse(&bad, None).err().as_deref(),
        Some("MaterialX: node 'noise': expected 1 to 16 octaves")
    );
}

#[test]
fn explicit_default_lobes_are_equivalent_to_omission() {
    let xml = r#"<materialx version="1.39">
        <standard_surface name="s" type="surfaceshader">
            <input name="coat_color" type="color3" value="1, 1, 1"/>
            <input name="coat_IOR" type="float" value="1.5"/>
            <input name="thin_walled" type="boolean" value="false"/>
            <input name="subsurface" type="float" value="0.0"/>
            <input name="sheen_roughness" type="float" value="0.3"/>
        </standard_surface>
    </materialx>"#;
    let hit = sample(&MaterialX::parse(xml, None).unwrap(), 0.25);
    assert_eq!(hit.color, Vec3::splat(0.8));
    assert_eq!(hit.coat, 0.);
    let changed = xml.replace(r#"value="1.5""#, r#"value="1.6""#);
    assert_eq!(
        MaterialX::parse(&changed, None).err().as_deref(),
        Some("MaterialX: only the literal default is supported for coat_IOR")
    );
    let linked=xml.replace("<standard_surface",r#"<constant name="tone" type="float"><input name="value" type="float" value="1.5"/></constant><standard_surface"#)
        .replace(r#"value="1.5"/>
            <input name="thin"#,"nodename=\"tone\"/>\n            <input name=\"thin");
    assert_eq!(
        MaterialX::parse(&linked, None).err().as_deref(),
        Some("MaterialX: only the literal default is supported for coat_IOR")
    );
}

#[test]
fn named_multioutputs_preserve_vector_and_color_channels() {
    let xml = r#"<materialx version="1.39">
        <nodegraph name="NG_channels">
            <texcoord name="uv" type="vector2"/>
            <separate2 name="position_channels" type="multioutput">
                <input name="in" type="vector2" nodename="uv"/>
            </separate2>
            <separate3 name="tint" type="multioutput">
                <input name="in" type="color3" value="0.25,0.5,0.75"/>
            </separate3>
            <separate4 name="mask" type="multioutput">
                <input name="in" type="color4" value="0,0,0,0.25"/>
            </separate4>
            <output name="u" type="float" nodename="position_channels" output="outx"/>
            <output name="v" type="float" nodename="position_channels" output="outy"/>
            <output name="blue" type="float" nodename="tint" output="outb"/>
            <output name="alpha" type="float" nodename="mask" output="outa"/>
        </nodegraph>
        <combine4 name="channels" type="color4">
            <input name="in1" type="float" nodegraph="NG_channels" output="u"/>
            <input name="in2" type="float" nodegraph="NG_channels" output="v"/>
            <input name="in3" type="float" nodegraph="NG_channels" output="blue"/>
            <input name="in4" type="float" nodegraph="NG_channels" output="alpha"/>
        </combine4>
        <colorcorrect name="bright" type="color4">
            <input name="in" type="color4" nodename="channels"/>
            <input name="exposure" type="float" value="1"/>
        </colorcorrect>
        <convert name="preview" type="surfaceshader">
            <input name="in" type="color4" nodename="bright"/>
        </convert>
    </materialx>"#;
    let hit = sample(&MaterialX::parse(xml, None).unwrap(), 0.375);
    assert!(hit.unlit);
    assert!(hit.emission.abs_diff_eq(Vec3::new(0.75, 0.25, 1.5), 1e-5));
    assert!((hit.opacity - 0.25).abs() < 1e-6);
    let bad = xml.replace("outa", "outw");
    assert_eq!(
        MaterialX::parse(&bad, None).err().as_deref(),
        Some("MaterialX: node 'channels': invalid named output for separate node")
    );
}

#[test]
fn shape_masks_and_cell_distances_are_evaluated_at_the_intersection() {
    let xml = r#"<materialx version="1.39">
        <circle name="disk" type="float">
            <input name="center" type="vector2" value="0.25,0.125"/>
            <input name="radius" type="float" value="0.2"/>
        </circle>
        <grid name="lines" type="color3">
            <input name="thickness" type="float" value="0.1"/>
        </grid>
        <worleynoise2d name="cells" type="vector2">
            <input name="jitter" type="float" value="0"/>
        </worleynoise2d>
        <extract name="distance_to_center" type="float">
            <input name="in" type="vector2" nodename="cells"/>
        </extract>
        <standard_surface name="ss" type="surfaceshader">
            <input name="base_color" type="color3" nodename="lines"/>
            <input name="metalness" type="float" nodename="disk"/>
            <input name="specular_roughness" type="float" nodename="distance_to_center"/>
        </standard_surface>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    let hit = sample(&graph, 0.25);
    assert_eq!(hit.metallic, 1.);
    assert_eq!(hit.color, Vec3::ZERO);
    assert!((hit.roughness - 0.25f32.hypot(0.375)).abs() < 1e-6);
    let edge = sample(&graph, 0.);
    assert_eq!(edge.metallic, 0.);
    assert_eq!(edge.color, Vec3::ONE);
}

#[test]
fn coordinate_transforms_distinguish_points_from_directions() {
    let xml = r#"<materialx version="1.39">
        <transformpoint name="origin" type="vector3">
            <input name="fromspace" type="string" value="object"/>
            <input name="tospace" type="string" value="world"/>
        </transformpoint>
        <transformvector name="vertical" type="vector3">
            <input name="fromspace" type="string" value="object"/>
            <input name="tospace" type="string" value="world"/>
            <input name="in" type="vector3" value="0,1,0"/>
        </transformvector>
        <add name="offset" type="vector3">
            <input name="in1" type="vector3" nodename="origin"/>
            <input name="in2" type="vector3" nodename="vertical"/>
        </add>
        <convert name="preview" type="surfaceshader">
            <input name="in" type="vector3" nodename="offset"/>
        </convert>
    </materialx>"#;
    let hit = sample(&MaterialX::parse(xml, None).unwrap(), 0.25);
    assert_eq!(hit.emission, Vec3::new(1., 1., 0.));
}

#[test]
fn udim_uses_concrete_bindings_and_filters_constant_borders_in_linear_light() {
    let xml = r#"<materialx version="1.39">
        <image name="paint" type="color3">
            <input name="file" type="filename" value="ink.&lt;UDIM&gt;.exr"/>
            <input name="default" type="color3" value="0,0,0.5"/>
            <input name="texcoord" type="vector2" value="0.5,0.5"/>
            <input name="uaddressmode" type="string" value="constant"/>
        </image>
        <surface_unlit name="shader" type="surfaceshader">
            <input name="emission_color" type="color3" nodename="paint"/>
        </surface_unlit>
    </materialx>"#;
    let tile = |rgb| {
        Arc::new(DynamicImage::ImageRgb32F(image::Rgb32FImage::from_pixel(
            1,
            1,
            image::Rgb(rgb),
        )))
    };
    let mut images = HashMap::from([
        ("ink.<UDIM>.exr".into(), tile([1., 1., 1.])),
        ("ink.1000.exr".into(), tile([2., 2., 2.])),
        ("ink.1001.exr.bak".into(), tile([3., 3., 3.])),
    ]);
    assert_eq!(
        MaterialX::with_images(xml, None, &images).err().as_deref(),
        Some("MaterialX: node 'paint': no bound UDIM tiles for 'ink.<UDIM>.exr'")
    );
    images.insert("ink.1001.exr".into(), tile([4., 0., 0.]));
    images.insert("ink.1002.exr".into(), tile([0., 6., 0.]));
    images.insert("ink.1011.exr".into(), tile([0., 0., 8.]));
    let sdk = xml.replace("&lt;UDIM&gt;", "<UDIM>");
    let graph = MaterialX::with_images(&sdk, None, &images).unwrap();
    assert_eq!(sample(&graph, 0.25).emission, 4. * Vec3::X);
    let at = |uv: &str| {
        let xml = xml.replace("0.5,0.5", uv);
        sample(&MaterialX::with_images(&xml, None, &images).unwrap(), 0.25).emission
    };
    assert_eq!(at("0.5,0.5"), 4. * Vec3::X);
    assert_eq!(at("1.5,0.5"), 6. * Vec3::Y);
    assert_eq!(at("0.5,1.5"), 8. * Vec3::Z);
    // The first tap lies outside the selected tile's constant-mode border.
    assert_eq!(at("1,0.5"), Vec3::new(0., 3., 0.25));
    for missing in ["2.5,0.5", "-0.5,0.5", "10.5,0.5"] {
        assert_eq!(at(missing), 0.5 * Vec3::Z);
    }
}

#[test]
fn compiled_color_literals_follow_each_render_working_space() {
    let xml = r#"<materialx version="1.39" colorspace="acescg">
        <standard_surface name="ss" type="surfaceshader">
            <input name="base_color" type="color3" value="0.5,0,0" colorspace="srgb_texture"/>
            <input name="emission_color" type="color3" value="1,0,0"/>
            <input name="emission" type="float" value="2"/>
            <input name="specular_roughness" type="float" value="0.5"/>
        </standard_surface>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    let srgb = sample(&graph, 0.);
    assert!(srgb.color.abs_diff_eq(Vec3::new(0.21404114, 0., 0.), 1e-6));
    // MaterialX cmlib AP1 red includes negative Rec.709 components.
    assert!(
        srgb.emission
            .abs_diff_eq(Vec3::new(3.410102, -0.26051283, -0.048006713), 2e-6)
    );
    let aces = sample_in(&graph, 0., ColorSpace::AcesCg);
    assert!(aces.color.abs_diff_eq(
        Vec3::new(0.6130974, 0.0701937, 0.0206156) * 0.21404114,
        1e-6
    ));
    assert_eq!(aces.emission, Vec3::X * 2.);
    assert_eq!(aces.roughness, 0.5);
    assert!(MaterialX::parse(&xml.replace("acescg", "unknown"), None).is_err());
}

#[test]
fn hdr_texture_primaries_change_without_changing_alpha_or_data() {
    let xml = r#"<materialx version="1.39">
        <image name="tex" type="color4">
            <input name="file" type="filename" value="source.exr" colorspace="lin_ap0"/>
        </image>
        <convert name="shader" type="surfaceshader">
            <input name="in" type="color4" nodename="tex"/>
        </convert>
    </materialx>"#;
    let image = image::Rgba32FImage::from_pixel(1, 1, Rgba([2., 0., 0., 0.25]));
    let images = HashMap::from([("source.exr".into(), Arc::new(image.into()))]);
    let evaluate = |xml: &str| {
        let graph = MaterialX::with_images(xml, None, &images).unwrap();
        sample_in(&graph, 0., ColorSpace::AcesCg)
    };
    let converted = evaluate(xml);
    assert!(
        converted
            .emission
            .abs_diff_eq(Vec3::new(2.9028786, -0.15310755, 0.0166323), 2e-6)
    );
    assert!((converted.opacity - 0.25).abs() < 1e-6);
    for raw in [
        xml.replace("lin_ap0", "raw"),
        xml.replace("color4", "vector4"),
    ] {
        let hit = evaluate(&raw);
        assert_eq!(hit.emission, Vec3::X * 2.);
        assert!((hit.opacity - 0.25).abs() < 1e-6);
    }
}

#[test]
fn graph_arithmetic_uses_working_primaries() {
    let xml = r#"<materialx version="1.39">
        <multiply name="product" type="color3">
            <input name="in1" type="color3" value="1,0,0"/>
            <input name="in2" type="color3" value="0,1,0"/>
        </multiply>
        <surface_unlit name="surface" type="surfaceshader">
            <input name="emission_color" type="color3" nodename="product"/>
        </surface_unlit>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    assert_eq!(sample(&graph, 0.).emission, Vec3::ZERO);
    let red = Vec3::new(0.6130974, 0.0701937, 0.0206156);
    let green = Vec3::new(0.3395231, 0.9163539, 0.1095698);
    let product = sample_in(&graph, 0., ColorSpace::AcesCg).emission;
    assert!(product.abs_diff_eq(red * green, 1e-6));
}

#[test]
fn wide_gamut_labels_match_on_literals_and_textures() {
    let xml = r#"<materialx version="1.39">
        <image name="tex" type="color3">
            <input name="file" type="filename" value="source.png" colorspace="srgb_displayp3"/>
        </image>
        <standard_surface name="shader" type="surfaceshader">
            <input name="base_color" type="color3" colorspace="srgb_displayp3" value="0.5,0,0"/>
            <input name="emission_color" type="color3" nodename="tex"/>
            <input name="emission" type="float" value="1"/>
        </standard_surface>
    </materialx>"#;
    let red = image::Rgba32FImage::from_pixel(1, 1, Rgba([0.5, 0., 0., 0.25]));
    let images = HashMap::from([("source.png".into(), Arc::new(red.into()))]);
    let p3 = Vec3::new(0.7357979, 0.0471799, 0.0035637);
    let bt2020 = Vec3::new(0.974895, 0.002180, 0.004797);
    let adobe = Vec3::new(0.8573283, 0.0981558, 0.02882793);
    for (label, expected) in [
        ("srgb_displayp3", p3 * 0.21404114),
        ("display-p3", p3 * 0.21404114),
        ("lin_displayp3", p3 * 0.5),
        ("lin_p3", p3 * 0.5),
        ("rec2020", bt2020 * 0.2595894),
        ("lin_rec2020", bt2020 * 0.5),
        ("adobergb", adobe * 0.21775553),
        ("lin_adobergb", adobe * 0.5),
    ] {
        let xml = xml.replace("srgb_displayp3", label);
        let graph = MaterialX::with_images(&xml, None, &images).unwrap();
        let hit = sample_in(&graph, 0.5, ColorSpace::AcesCg);
        assert!(hit.color.abs_diff_eq(expected, 2e-6), "{label}");
        assert!(hit.emission.abs_diff_eq(expected, 2e-6), "{label}");
    }
}

#[test]
fn image_labels_override_embedded_color_but_leave_alpha_alone() {
    let xml = r#"<materialx version="1.39">
        <image name="tex" type="color4">
            <input name="file" type="filename" value="source.png"/>
        </image>
        <convert name="shader" type="surfaceshader">
            <input name="in" type="color4" nodename="tex"/>
        </convert>
    </materialx>"#;
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_chunk(png::chunk::ChunkType(*b"cICP"), &[12, 13, 0, 1])
        .unwrap();
    let rgba = [255, 0, 0, 64];
    writer.write_image_data(&rgba).unwrap();
    writer.finish().unwrap();
    let pixels = image::RgbaImage::from_pixel(1, 1, Rgba(rgba));
    let image = MaterialImage::from_file(Arc::new(pixels.into()), &bytes);
    let images = HashMap::from([("source.png".into(), image)]);
    for (label, expected) in [
        ("", Vec3::new(0.7357979, 0.0471799, 0.0035637)),
        (
            " colorspace=\"lin_adobergb\"",
            Vec3::new(0.8573283, 0.0981558, 0.02882793),
        ),
        (" colorspace=\"raw\"", Vec3::X),
    ] {
        let xml = xml.replace("type=\"filename\"", &format!("type=\"filename\"{label}"));
        let graph = MaterialX::with_managed_images(&xml, None, &images).unwrap();
        let hit = sample_in(&graph, 0.5, ColorSpace::AcesCg);
        assert!(hit.emission.abs_diff_eq(expected, 2e-6), "{label}");
        assert!((hit.opacity - 64. / 255.).abs() < 1e-6);
    }
}

#[test]
fn exr_textures_unassociate_color_but_preserve_raw_channels() {
    use exr::prelude::{Encoding as Compression, Image, SpecificChannels, WritableImage};
    let xml = r#"<materialx version="1.39">
        <image name="tex" type="color4">
            <input name="file" type="filename" value="source.exr"/>
        </image>
        <convert name="shader" type="surfaceshader">
            <input name="in" type="color4" nodename="tex"/>
        </convert>
    </materialx>"#;
    let channels =
        SpecificChannels::rgba(|_: exr::math::Vec2<usize>| (0.5_f32, 0_f32, 0_f32, 0.25_f32));
    let mut exr = Image::from_encoded_channels((1, 1), Compression::SMALL_LOSSLESS, channels);
    for tag in [None, Some(ColorSpace::AcesCg.chromaticities())] {
        exr.attributes.chromaticities = tag;
        let mut bytes = std::io::Cursor::new(Vec::new());
        exr.write().to_buffered(&mut bytes).unwrap();
        let pixels = image::Rgba32FImage::from_pixel(1, 1, Rgba([0.5, 0., 0., 0.25]));
        let image = MaterialImage::from_file(Arc::new(pixels.into()), bytes.get_ref());
        let images = HashMap::from([("source.exr".into(), image)]);
        let rec709 = Vec3::new(0.6130974, 0.0701937, 0.0206156);
        for (label, expected) in [
            (
                "",
                if tag.is_some() {
                    Vec3::X * 2.
                } else {
                    rec709 * 2.
                },
            ),
            (" colorspace=\"lin_rec709\"", rec709 * 2.),
            (" colorspace=\"acescg\"", Vec3::X * 2.),
            (" colorspace=\"raw\"", Vec3::X * 0.5),
        ] {
            let xml = xml.replace("type=\"filename\"", &format!("type=\"filename\"{label}"));
            let graph = MaterialX::with_managed_images(&xml, None, &images).unwrap();
            let hit = sample_in(&graph, 0.5, ColorSpace::AcesCg);
            assert!(hit.emission.abs_diff_eq(expected, 2e-6), "{label}");
            assert!((hit.opacity - 0.25).abs() < 1e-6);
        }
    }
}

mod closures;
mod displacement;
mod resources;
mod transport;
mod typed;
