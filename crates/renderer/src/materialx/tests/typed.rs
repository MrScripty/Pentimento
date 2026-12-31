use super::*;

fn graph(nodes: &str, t: &str) -> String {
    format!(
        r#"<materialx version="1.39">{nodes}
    <convert name="shader" type="surfaceshader" nodedef="ND_convert_{t}_surfaceshader">
        <input name="in" type="{t}" nodename="result"/>
    </convert></materialx>"#
    )
}

fn evaluate(nodes: &str, t: &str) -> Vec3 {
    let compiled = MaterialX::parse(&graph(nodes, t), None).unwrap();
    sample(&compiled, 0.25).emission
}

#[test]
fn integer_arithmetic_and_ordering_survive_float_precision_limits() {
    let xml = r#"
      <add name="exact" type="integer">
        <input name="in1" type="integer" value="16777216"/>
        <input name="in2" type="integer" value="1"/>
      </add>
      <ifgreater name="different" type="boolean">
        <input name="value1" type="integer" nodename="exact"/>
        <input name="value2" type="integer" value="16777216"/>
      </ifgreater>
      <subtract name="delta" type="integer">
        <input name="in1" type="integer" nodename="exact"/>
        <input name="in2" type="integer" value="16777215"/>
      </subtract>
      <ifequal name="result" type="integer">
        <input name="value1" type="boolean" nodename="different"/>
        <input name="value2" type="boolean" value="true"/>
        <input name="in1" type="integer" nodename="delta"/>
      </ifequal>"#;
    assert_eq!(evaluate(xml, "integer"), Vec3::splat(2.));
    for bad in ["2147483648", "1.5", "true"] {
        let source = graph(&xml.replace("16777215", bad), "integer");
        assert!(MaterialX::parse(&source, None).is_err());
    }
}

#[test]
fn boolean_logic_conversions_and_typed_comparisons() {
    let nodes = r#"
      <floor name="i" type="integer"><input name="in" type="float" value="-0.1"/></floor>
      <convert name="b" type="boolean"><input name="in" type="integer" nodename="i"/></convert>
      <not name="n" type="boolean"><input name="in" type="boolean" nodename="b"/></not>
      <xor name="x" type="boolean">
        <input name="in1" type="boolean" nodename="b"/>
        <input name="in2" type="boolean" nodename="n"/>
      </xor>
      <and name="result" type="boolean">
        <input name="in1" type="boolean" nodename="x"/>
        <input name="in2" type="boolean" value="true"/>
      </and>"#;
    assert_eq!(evaluate(nodes, "boolean"), Vec3::ONE);
    assert_eq!(
        evaluate(
            &nodes.replace("value=\"true\"", "value=\"false\""),
            "boolean"
        ),
        Vec3::ZERO
    );
    assert!(
        MaterialX::parse(
            &graph(&nodes.replace("value=\"true\"", "value=\"1\""), "boolean"),
            None
        )
        .is_err()
    );
}

#[test]
fn switch_uses_ten_upper_bounds_and_zero_outside_the_last() {
    for (t, which, expected) in [
        ("integer", "-2", 1.),
        ("float", "0.999", 1.),
        ("float", "1.0", 2.),
        ("integer", "9", 10.),
        ("float", "10.0", 0.),
    ] {
        let nodes = format!(
            r#"<switch name="result" type="float">
          <input name="in1" type="float" value="1"/>
          <input name="in2" type="float" value="2"/>
          <input name="in10" type="float" value="10"/>
          <input name="which" type="{t}" value="{which}"/>
        </switch>"#
        );
        assert_eq!(evaluate(&nodes, "float"), Vec3::splat(expected));
    }
}

#[test]
fn matrices_compose_in_document_order_and_transform_homogeneous_points() {
    let nodes = r#"
      <constant name="scale" type="matrix33">
        <input name="value" type="matrix33" value="2,0,0, 0,3,0, 0,0,1"/>
      </constant>
      <creatematrix name="move" type="matrix33">
        <input name="in3" type="vector3" value="4,5,1"/>
      </creatematrix>
      <multiply name="both" type="matrix33">
        <input name="in1" type="matrix33" nodename="scale"/>
        <input name="in2" type="matrix33" nodename="move"/>
      </multiply>"#;
    let point = r#"<transformmatrix name="result" type="vector2">
      <input name="in" type="vector2" value="1,2"/>
      <input name="mat" type="matrix33" nodename="both"/>
    </transformmatrix>"#;
    assert_eq!(
        evaluate(&format!("{nodes}{point}"), "vector2"),
        Vec3::new(6., 11., 0.)
    );
    let determinant = r#"<determinant name="result" type="float"><input name="in" type="matrix33" nodename="both"/></determinant>"#;
    assert_eq!(
        evaluate(&format!("{nodes}{determinant}"), "float"),
        Vec3::splat(6.)
    );
    let reverse = r#"<invertmatrix name="reverse" type="matrix33"><input name="in" type="matrix33" nodename="both"/></invertmatrix>"#;
    let inverse = point.replace("both", "reverse").replace("1,2", "6,11");
    assert!(
        evaluate(&format!("{nodes}{reverse}{inverse}"), "vector2")
            .abs_diff_eq(Vec3::new(1., 2., 0.), 1e-5)
    );
    assert!(
        MaterialX::parse(
            &graph(
                &format!("{nodes}{point}").replace("2,0,0, 0,3,0, 0,0,1", "1,2,3"),
                "vector2"
            ),
            None
        )
        .is_err()
    );
}

#[test]
fn geometry_properties_distinguish_typed_bindings_and_live_defaults() {
    let source = graph(
        r#"<texcoord name="uv" type="vector2"/>
        <geompropvalue name="result" type="vector2">
          <input name="geomprop" type="string" value="uv_override"/>
          <input name="default" type="vector2" nodename="uv"/>
        </geompropvalue>"#,
        "vector2",
    );
    let normal = MaterialX::parse(&source, None).unwrap();
    assert_eq!(sample(&normal, 0.5).emission, Vec3::new(0.5, 0.125, 0.));
    let compile = |property| {
        MaterialX::with_bindings(
            &source,
            None,
            &HashMap::new(),
            &HashMap::from([("uv_override".to_owned(), property)]),
        )
    };
    let bound = compile(GeometryProperty::Vector2([0.25, 0.75])).unwrap();
    assert_eq!(sample(&bound, 0.5).emission, Vec3::new(0.25, 0.75, 0.));
    assert!(compile(GeometryProperty::Float(1.)).is_err());
    assert!(compile(GeometryProperty::Vector2([f32::NAN, 0.])).is_err());
}

#[test]
fn triplanar_blends_axes_and_latlong_rotates_periodically() {
    let images = HashMap::from(
        [
            ("x".into(), [255, 0, 0, 255]),
            ("y".into(), [0, 255, 0, 255]),
            ("z".into(), [0, 0, 255, 255]),
        ]
        .map(|(key, rgba)| {
            (
                key,
                Arc::new(DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
                    1,
                    1,
                    Rgba(rgba),
                ))),
            )
        }),
    );
    let source = graph(
        r#"<triplanarprojection name="result" type="color3">
        <input name="filex" type="filename" value="x"/>
        <input name="filey" type="filename" value="y"/>
        <input name="filez" type="filename" value="z"/>
        <input name="normal" type="vector3" value="-1,2,0"/>
        <input name="blend" type="float" value="0.5"/>
        <input name="frameendaction" type="string" value="constant"/>
    </triplanarprojection>"#,
        "color3",
    );
    let compiled = MaterialX::with_images(&source, None, &images).unwrap();
    assert!(!compiled.requires_uv());
    assert!(
        sample(&compiled, 0.25)
            .emission
            .abs_diff_eq(Vec3::new(0.2, 0.8, 0.), 1e-5)
    );
    assert!(
        MaterialX::with_images(&source.replace("constant", "periodic"), None, &images).is_err()
    );
    let screen = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
    let images = HashMap::from([("env".into(), Arc::new(DynamicImage::ImageRgba8(screen)))]);
    for (degree, expected) in [(-90, Vec3::X), (90, Vec3::Y), (270, Vec3::X)] {
        let source = graph(
            &format!(
                r#"<latlongimage name="result" type="color3">
            <input name="file" type="filename" value="env"/>
            <input name="rotation" type="float" value="{degree}"/>
        </latlongimage>"#
            ),
            "color3",
        );
        let compiled = MaterialX::with_images(&source, None, &images).unwrap();
        assert_eq!(sample(&compiled, 0.25).emission, expected);
    }
}

#[test]
fn surface_dot_and_mix_composite_associated_unlit_colors_only() {
    let xml = r#"<materialx version="1.39">
      <surface_unlit name="red" type="surfaceshader">
        <input name="emission_color" type="color3" value="1,0,0"/>
        <input name="opacity" type="float" value="0.25"/>
      </surface_unlit>
      <surface_unlit name="blue" type="surfaceshader">
        <input name="emission_color" type="color3" value="0,0,1"/>
        <input name="opacity" type="float" value="0.75"/>
      </surface_unlit>
      <mix name="over" type="surfaceshader">
        <input name="fg" type="surfaceshader" nodename="red"/>
        <input name="bg" type="surfaceshader" nodename="blue"/>
        <input name="mix" type="float" value="0.5"/>
      </mix>
      <dot name="out" type="surfaceshader">
        <input name="in" type="surfaceshader" nodename="over"/>
      </dot>
    </materialx>"#;
    let compiled = MaterialX::parse(xml, Some("out")).unwrap();
    let hit = sample(&compiled, 0.25);
    assert!(hit.unlit);
    assert_eq!(hit.emission, Vec3::new(0.25, 0., 0.75));
    assert!((hit.opacity - 0.5).abs() < 1e-6);
    let lit = xml
        .replace(
            "<mix ",
            r#"<standard_surface name="lit" type="surfaceshader"/><mix "#,
        )
        .replace(r#"nodename="red""#, r#"nodename="lit""#);
    assert!(MaterialX::parse(&lit, Some("out")).is_err());
}

#[test]
fn frame_is_an_independent_application_property() {
    let source = graph(r#"<frame name="result" type="float"/>"#, "float");
    let compile = |name: &str, value| {
        MaterialX::with_bindings(
            &source,
            None,
            &HashMap::new(),
            &HashMap::from([(name.to_owned(), value)]),
        )
    };
    let frame = GeometryProperty::Float(12.5);
    let default = compile("frame", frame).unwrap();
    let explicit = compile("pentimento:frame", frame).unwrap();
    assert_eq!(sample(&default, 0.25).emission, Vec3::ONE);
    assert_eq!(sample(&explicit, 0.25).emission, Vec3::splat(12.5));
    assert!(compile("pentimento:frame", GeometryProperty::Integer(5)).is_err());
}
