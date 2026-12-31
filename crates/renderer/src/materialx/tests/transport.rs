use super::*;

#[test]
fn linked_edf_respects_exposure_and_the_bound_source_position() {
    let xml = r#"<materialx version="1.39">
        <uniform_edf name="a" type="EDF"><input name="color" type="color3" value="1,0,0"/></uniform_edf>
        <uniform_edf name="b" type="EDF"><input name="color" type="color3" value="0,0,1"/></uniform_edf>
        <mix name="tint" type="EDF">
            <input name="bg" type="EDF" nodename="a"/>
            <input name="fg" type="EDF" nodename="b"/>
            <input name="mix" type="float" value="0.25"/>
        </mix>
        <multiply name="output" type="EDF">
            <input name="in1" type="EDF" nodename="tint"/>
            <input name="in2" type="float" value="2"/>
        </multiply>
        <light name="source" type="lightshader">
            <input name="edf" type="EDF" nodename="output"/>
            <input name="intensity" type="float" value="3"/>
            <input name="exposure" type="float" value="1"/>
        </light>
        <dot name="lamp" type="lightshader"><input name="in" type="lightshader" nodename="source"/></dot>
    </materialx>"#;
    assert!(MaterialXLight::parse(xml, None).is_err());
    let properties = HashMap::from([(
        "pentimento:position".to_owned(),
        GeometryProperty::Vector3([0., 0., 2.]),
    )]);
    let light =
        MaterialXLight::with_bindings(xml, Some("lamp"), &HashMap::new(), &properties).unwrap();
    let s = light.sample(Vec3::ZERO, false).unwrap();
    assert_eq!(s.direction, Vec3::Z);
    assert_eq!(s.distance, 2.);
    assert!(!s.shadows);
    assert_eq!(s.irradiance, Vec3::new(2.25, 0., 0.75));
    assert!(light.sample(Vec3::Z * 2., true).is_none());
}

#[test]
fn spot_uses_shifted_decay_and_cosine_cone_cutoffs() {
    let xml = r#"<materialx version="1.39">
      <spot_light name="spot" type="lightshader">
        <input name="position" type="vector3" value="0,0,0"/>
        <input name="direction" type="vector3" value="0,0,2"/>
        <input name="color" type="color3" value="1,0.5,0.25"/>
        <input name="intensity" type="float" value="8"/>
        <input name="inner_angle" type="float" value="0.9"/>
        <input name="outer_angle" type="float" value="0.5"/>
      </spot_light></materialx>"#;
    let lamp = MaterialXLight::parse(xml, None).unwrap();
    let axis = lamp.sample(Vec3::Z * 3., true).unwrap();
    assert_eq!(axis.irradiance, Vec3::new(0.5, 0.25, 0.125));
    assert!(axis.shadows);
    let edge = lamp
        .sample(Vec3::new(0.51f32.sqrt(), 0., 0.7), true)
        .unwrap();
    assert!(edge.irradiance.abs_diff_eq(Vec3::new(1., 0.5, 0.25), 1e-5));
    assert!(lamp.sample(Vec3::X, true).is_none());
    for invalid in [
        xml.replace("0,0,2", "0,0,0"),
        xml.replace("0.9", "0.2"),
        xml.replace("0.9", "1.5"),
    ] {
        assert!(MaterialXLight::parse(&invalid, None).is_err());
    }
}

#[test]
fn lights_support_static_textures_and_reject_surface_and_clock_dependencies() {
    let xml = r#"<materialx version="1.39">
      <image name="tint" type="color3">
        <input name="file" type="filename" value="swatch"/>
        <input name="texcoord" type="vector2" value="0.25,0.5"/>
      </image>
      <directional_light name="sky" type="lightshader">
        <input name="color" type="color3" nodename="tint"/>
        <input name="direction" type="vector3" value="0,0,-1"/>
        <input name="intensity" type="float" value="2"/>
      </directional_light></materialx>"#;
    let raw = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
    let image = MaterialImage::inline(Arc::new(DynamicImage::ImageRgba8(raw)), false, false);
    let images = HashMap::from([("swatch".to_owned(), image)]);
    let compile = |xml: &str| MaterialXLight::with_bindings(xml, None, &images, &HashMap::new());
    let light = compile(xml).unwrap().sample(Vec3::ZERO, true).unwrap();
    assert_eq!(light.irradiance, 2. * Vec3::X);
    assert_eq!(light.direction, Vec3::Z);
    assert!(light.distance.is_infinite());
    let geo = xml.replace(
        r#"<input name="texcoord" type="vector2" value="0.25,0.5"/>"#,
        "",
    );
    assert!(compile(&geo).is_err());
    let clock = xml
        .replace("<image ", r#"<time name="seconds" type="float"/><image "#)
        .replace(r#"value="2""#, r#"nodename="seconds""#);
    assert!(compile(&clock).is_err());
}

#[test]
fn volume_coefficients_and_emission_use_different_color_rules() {
    let xml = r#"<materialx version="1.39">
      <anisotropic_vdf name="scatter" type="VDF">
        <input name="scattering" type="vector3" value="0.1,0.2,0.3"/>
        <input name="anisotropy" type="float" value="-0.25"/>
      </anisotropic_vdf>
      <absorption_vdf name="absorb" type="VDF"><input name="absorption" type="vector3" value="1,0,0"/></absorption_vdf>
      <add name="all" type="VDF">
        <input name="in1" type="VDF" nodename="scatter"/>
        <input name="in2" type="VDF" nodename="absorb"/>
      </add>
      <multiply name="twice" type="VDF">
        <input name="in1" type="VDF" nodename="all"/>
        <input name="in2" type="float" value="2"/>
      </multiply>
      <uniform_edf name="glow" type="EDF"><input name="color" type="color3" value="1,0,0"/></uniform_edf>
      <volume name="v" type="volumeshader">
        <input name="vdf" type="VDF" nodename="twice"/>
        <input name="edf" type="EDF" nodename="glow"/>
      </volume>
      <volumematerial name="bound" type="material"><input name="volumeshader" type="volumeshader" nodename="v"/></volumematerial>
    </materialx>"#;
    let graph = MaterialX::parse(xml, None).unwrap();
    assert!(graph.volume_only() && !graph.can_emit());
    let boundary = sample(&graph, 0.25);
    assert_eq!((boundary.opacity, boundary.emission), (0., Vec3::ZERO));
    for space in [ColorSpace::Rec709, ColorSpace::AcesCg] {
        let m = graph.medium(space).unwrap().unwrap();
        assert_eq!(m.absorption, 2. * Vec3::X);
        assert_eq!(m.scattering, Vec3::new(0.2, 0.4, 0.6));
        assert_eq!(m.anisotropy, -0.25);
        assert!(m.emission.abs_diff_eq(space.from_rec709() * Vec3::X, 1e-5));
    }
    let bad = MaterialX::parse(&xml.replace("-0.25", "1.0"), None).unwrap();
    assert!(bad.medium(ColorSpace::Rec709).is_err());
    let varying = xml
        .replace(
            "<absorption_vdf ",
            r#"<position name="p" type="vector3"/><absorption_vdf "#,
        )
        .replace(
            r#"name="absorption" type="vector3" value="1,0,0""#,
            r#"name="absorption" type="vector3" nodename="p""#,
        );
    assert!(MaterialX::parse(&varying, None).is_err());
}
