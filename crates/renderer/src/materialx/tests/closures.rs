use super::*;

fn graph(nodes: &str) -> Result<MaterialX, String> {
    MaterialX::parse(
        &format!(
            r#"<materialx version="1.39">
      <texcoord name="coords" type="vector2"/>
      <extract name="u" type="float"><input name="in" type="vector2" nodename="coords"/></extract>
      {nodes}
    </materialx>"#
        ),
        Some("paint"),
    )
}

fn bsdf(nodes: &str) -> Result<MaterialX, String> {
    graph(&format!(
        r#"{nodes}
      <surface name="paint" type="surfaceshader">
        <input name="bsdf" type="BSDF" nodename="model"/>
      </surface>"#
    ))
}

#[test]
fn disney_tinted_dielectric_is_independent_of_ior() {
    let defaults = graph(r#"<disney_principled name="paint" type="surfaceshader"/>"#).unwrap();
    let hit = sample(&defaults, 0.5);
    assert_eq!(hit.color, Vec3::splat(0.16));
    assert_eq!(hit.dielectric_f0, Vec3::splat(0.04));
    assert_eq!(hit.roughness, 0.5);
    let material = graph(
        r#"<disney_principled name="paint" type="surfaceshader">
      <input name="baseColor" type="color3" value="0.5,1,0"/>
      <input name="ior" type="float" value="2"/>
      <input name="specular" type="float" nodename="u"/>
      <input name="specularTint" type="float" value="0.5"/>
      <input name="clearcoat" type="float" value="0.75"/>
      <input name="clearcoatGloss" type="float" nodename="u"/>
      <input name="metallic" type="float" value="0.2"/>
      <input name="roughness" type="float" nodename="u"/>
    </disney_principled>"#,
    )
    .unwrap();
    for u in [0.25, 0.75] {
        let h = sample(&material, u);
        assert!(
            h.dielectric_f0
                .abs_diff_eq(Vec3::new(0.06, 0.08, 0.04) * u, 1e-6)
        );
        assert_eq!(h.metallic, 0.2);
        assert_eq!(h.roughness, u);
        assert!(h.diffuse_bsdf.unwrap().burley);
        assert_eq!(h.coat, 0.75);
        assert_eq!(h.coat_roughness, 1. - u);
    }
}

#[test]
fn diffuse_graphs_retain_emission_and_have_no_grazing_specular() {
    let material = graph(
        r#"
      <oren_nayar_diffuse_bsdf name="red" type="BSDF">
        <input name="color" type="color3" value="1,0,0"/>
        <input name="weight" type="float" value="0.5"/>
      </oren_nayar_diffuse_bsdf>
      <oren_nayar_diffuse_bsdf name="blue" type="BSDF">
        <input name="color" type="color3" value="0,0,1"/>
      </oren_nayar_diffuse_bsdf>
      <mix name="both" type="BSDF">
        <input name="bg" type="BSDF" nodename="red"/>
        <input name="fg" type="BSDF" nodename="blue"/>
        <input name="mix" type="float" nodename="u"/>
      </mix>
      <multiply name="coat" type="BSDF">
        <input name="in1" type="BSDF" nodename="both"/>
        <input name="in2" type="color3" value="1,1,0.5"/>
      </multiply>
      <uniform_edf name="emitter" type="EDF">
        <input name="color" type="color3" value="16,8,0"/>
      </uniform_edf>
      <multiply name="weighted" type="EDF">
        <input name="in1" type="EDF" nodename="emitter"/>
        <input name="in2" type="float" nodename="u"/>
      </multiply>
      <surface name="paint" type="surfaceshader">
        <input name="bsdf" type="BSDF" nodename="coat"/>
        <input name="edf" type="EDF" nodename="weighted"/>
        <input name="opacity" type="float" nodename="u"/>
      </surface>"#,
    )
    .unwrap();
    assert!(material.can_emit());
    let hit = sample(&material, 0.25);
    let grazing = Vec3::new(1., 0., 0.03).normalize();
    let reflected = Vec3::new(-1., 0., 0.03).normalize();
    assert_eq!(hit.emission, Vec3::new(4., 2., 0.));
    assert_eq!(hit.color, Vec3::new(0.375, 0., 0.125));
    assert!(hit.diffuse_bsdf.unwrap().standalone);
    assert_eq!(hit.dielectric_f0, Vec3::ZERO);
    assert_eq!(hit.shine(grazing, reflected), Vec3::ZERO);
    assert!(
        hit.brdf(grazing, reflected)
            .abs_diff_eq(hit.color / std::f32::consts::PI, 1e-6)
    );
    assert!((hit.opacity - 0.25).abs() < 1e-6);
    let black = graph(r#"<surface name="paint" type="surfaceshader"/>"#).unwrap();
    assert!(!black.can_emit());
    assert!(sample(&black, 0.5).unlit);
}

#[test]
fn separate_microfacet_and_diffuse_roughness_survive_layering() {
    let material = bsdf(
        r#"
      <roughness_anisotropy name="alpha" type="vector2">
        <input name="roughness" type="float" nodename="u"/>
      </roughness_anisotropy>
      <generalized_schlick_bsdf name="reflect" type="BSDF">
        <input name="color0" type="color3" value="0.05,0.04,0.03"/>
        <input name="roughness" type="vector2" nodename="alpha"/>
      </generalized_schlick_bsdf>
      <burley_diffuse_bsdf name="base" type="BSDF">
        <input name="roughness" type="float" value="0.8"/>
      </burley_diffuse_bsdf>
      <layer name="model" type="BSDF">
        <input name="base" type="BSDF" nodename="base"/>
        <input name="top" type="BSDF" nodename="reflect"/>
      </layer>"#,
    )
    .unwrap();
    let h = sample(&material, 0.25);
    assert_eq!(h.dielectric_f0, Vec3::new(0.05, 0.04, 0.03));
    assert_eq!(h.roughness, 0.25);
    assert_eq!(h.color, Vec3::splat(0.18));
    let d = h.diffuse_bsdf.unwrap();
    assert!(d.burley && !d.standalone);
    assert_eq!(d.roughness, 0.8);
}

#[test]
fn dielectric_rt_and_complex_ior_conductor_use_distinct_lobes() {
    let glass = bsdf(
        r#"<dielectric_bsdf name="model" type="BSDF">
      <input name="scatter_mode" type="string" value="RT"/>
      <input name="roughness" type="vector2" value="0.25,0.25"/>
      <input name="ior" type="float" value="2"/>
    </dielectric_bsdf>"#,
    )
    .unwrap();
    let h = sample(&glass, 0.5);
    assert_eq!(h.glass, 1.);
    assert_eq!(h.ior, 2.);
    assert_eq!(h.roughness, 0.5);
    assert!(h.dielectric_f0.abs_diff_eq(Vec3::splat(1. / 9.), 1e-6));
    let metal = bsdf(
        r#"<conductor_bsdf name="model" type="BSDF">
      <input name="ior" type="color3" value="1,1,2"/>
      <input name="extinction" type="color3" value="0,2,1"/>
    </conductor_bsdf>"#,
    )
    .unwrap();
    let h = sample(&metal, 0.5);
    assert_eq!(h.metallic, 1.);
    assert_eq!(h.color, Vec3::new(0., 0.5, 0.2));
}

#[test]
fn unsupported_lobes_and_controls_are_never_discarded() {
    for port in ["specTrans", "anisotropic", "subsurface", "sheen"] {
        assert!(
            graph(&format!(
                r#"<disney_principled name="paint" type="surfaceshader">
          <input name="{port}" type="float" value="1"/>
        </disney_principled>"#
            ))
            .is_err()
        );
    }
    for nodes in [
        r#"<dielectric_bsdf name="model" type="BSDF"><input name="roughness" type="vector2" value="0.1,0.2"/></dielectric_bsdf>"#,
        r#"<dielectric_bsdf name="model" type="BSDF"><input name="scatter_mode" type="string" value="T"/></dielectric_bsdf>"#,
        r#"<generalized_schlick_bsdf name="model" type="BSDF"><input name="exponent" type="float" value="2"/></generalized_schlick_bsdf>"#,
        r#"<conductor_bsdf name="model" type="BSDF"><input name="thinfilm_thickness" type="float" value="250"/></conductor_bsdf>"#,
        r#"<oren_nayar_diffuse_bsdf name="model" type="BSDF"><input name="energy_compensation" type="boolean" value="true"/></oren_nayar_diffuse_bsdf>"#,
        r#"<burley_diffuse_bsdf name="a" type="BSDF"/><burley_diffuse_bsdf name="b" type="BSDF"><input name="roughness" type="float" value="0.2"/></burley_diffuse_bsdf><mix name="model" type="BSDF"><input name="fg" type="BSDF" nodename="a"/><input name="bg" type="BSDF" nodename="b"/></mix>"#,
        r#"<subsurface_bsdf name="model" type="BSDF"/>"#,
    ] {
        assert!(bsdf(nodes).is_err(), "{nodes}");
    }
}
