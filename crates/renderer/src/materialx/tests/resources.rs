use super::*;

#[test]
fn local_outputs_are_typed_lazy_and_shared_within_each_instance() {
    // Validated against MaterialX 1.39.4. The green output selects one
    // channel of a multi-output node inside a multi-output definition.
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_paint" node="paint">
    <input name="level" type="float" value="0.25"/>
    <output name="amount" type="float"/>
    <output name="tint" type="color3"/>
    <output name="green" type="float"/>
  </nodedef>
  <nodegraph name="NG_paint" nodedef="ND_paint">
    <multiply name="amount_node" type="float">
      <input name="in1" type="float" interfacename="level"/>
      <input name="in2" type="float" value="2"/>
    </multiply>
    <multiply name="tint_node" type="color3">
      <input name="in1" type="color3" value="1,0.5,0"/>
      <input name="in2" type="float" nodename="amount_node"/>
    </multiply>
    <separate3 name="channels" type="multioutput">
      <input name="in" type="color3" nodename="tint_node"/>
    </separate3>
    <output name="tint" type="color3" nodename="tint_node"/>
    <output name="amount" type="float" nodename="amount_node"/>
    <output name="green" type="float" nodename="channels" output="outg"/>
  </nodegraph>
  <paint name="dark" type="multioutput" nodedef="ND_paint"/>
  <paint name="light" type="multioutput">
    <input name="level" type="float" value="0.75"/>
  </paint>
  <surface_unlit name="finish" type="surfaceshader">
    <input name="emission" type="float" nodename="light" output="amount"/>
    <input name="emission_color" type="color3" nodename="dark" output="tint"/>
    <input name="opacity" type="float" nodename="light" output="green"/>
  </surface_unlit>
</materialx>"#;
    let compiled = MaterialX::parse(xml, None).unwrap();
    let hit = sample(&compiled, 0.25);
    assert_eq!(hit.emission, Vec3::new(0.75, 0.375, 0.));
    assert!((hit.opacity - 0.75).abs() < 1e-6);
    for output in ["missing", "amount"] {
        let wrong = xml.replace(r#"output="tint""#, &format!(r#"output="{output}""#));
        assert!(MaterialX::parse(&wrong, None).is_err());
    }
    let unsupported = xml.replace("separate3", "vendor_unavailable");
    assert!(MaterialX::parse(&unsupported, None).is_err());
    let unneeded = unsupported.replace(r#"output="green""#, r#"output="amount""#);
    assert!(MaterialX::parse(&unneeded, None).is_ok());
}

#[test]
fn named_uniforms_resolve_without_opening_unbound_files() {
    let xml = r#"<materialx version="1.39" fileprefix="textures/">
        <geompropvalueuniform name="path" type="filename">
            <input name="geomprop" type="string" value="mask"/>
            <input name="default" type="filename" value="unbound.png"/>
        </geompropvalueuniform>
        <dot name="alias" type="filename"><input name="in" type="filename" nodename="path"/></dot>
        <constant name="method" type="string"><input name="value" type="string" value="closest"/></constant>
        <image name="tex" type="color3">
            <input name="file" type="filename" nodename="alias" colorspace="srgb_texture"/>
            <input name="texcoord" type="vector2" value="0.4,0.5"/>
            <input name="filtertype" type="string" nodename="method"/>
        </image>
        <surface_unlit name="sink" type="surfaceshader">
            <input name="emission_color" type="color3" nodename="tex"/>
        </surface_unlit>
    </materialx>"#;
    let raw = image::RgbaImage::from_raw(2, 1, vec![128, 0, 0, 255, 0, 255, 0, 255]).unwrap();
    let tex = MaterialImage::inline(Arc::new(DynamicImage::ImageRgba8(raw)), false, false);
    let images = HashMap::from([("textures/mask.png".to_owned(), tex)]);
    let compile = |property| {
        MaterialX::with_bindings(
            xml,
            None,
            &images,
            &HashMap::from([("mask".to_owned(), property)]),
        )
    };
    let compiled = compile(GeometryProperty::Filename("mask.png".to_owned())).unwrap();
    let hit = sample(&compiled, 0.25);
    assert!(hit.emission.abs_diff_eq(Vec3::X * 0.21586, 1e-5));
    assert!(compile(GeometryProperty::String("mask.png".to_owned())).is_err());
    assert!(compile(GeometryProperty::Filename("/etc/passwd".to_owned())).is_err());
    assert!(MaterialX::with_managed_images(xml, None, &images).is_err());
}
