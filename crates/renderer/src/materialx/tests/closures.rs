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
        assert_eq!(h.diffuse_bsdf.unwrap().model, Rough::Burley);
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
    assert!(d.model == Rough::Burley && !d.standalone);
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
    assert!(
        graph(
            r#"<disney_principled name="paint" type="surfaceshader">
          <input name="specTrans" type="float" value="1"/>
        </disney_principled>"#
        )
        .is_err()
    );
    let over = |top: &str| {
        format!(
            r#"{top}<burley_diffuse_bsdf name="b" type="BSDF"/><layer name="model" type="BSDF">
               <input name="top" type="BSDF" nodename="a"/><input name="base" type="BSDF" nodename="b"/></layer>"#
        )
    };
    for nodes in [
        r#"<generalized_schlick_bsdf name="model" type="BSDF"><input name="exponent" type="float" value="2"/></generalized_schlick_bsdf>"#,
        r#"<subsurface_bsdf name="model" type="BSDF"><input name="anisotropy" type="float" value="0.2"/></subsurface_bsdf>"#,
        r#"<sheen_bsdf name="model" type="BSDF"><input name="mode" type="string" value="charlie"/></sheen_bsdf>"#,
        // Nothing can lie directly below glass.
        &over(r#"<dielectric_bsdf name="a" type="BSDF"><input name="scatter_mode" type="string" value="RT"/></dielectric_bsdf>"#),
        &(0..5).fold(
            r#"<burley_diffuse_bsdf name="m0" type="BSDF"/><conductor_bsdf name="metal" type="BSDF"/>"#.to_owned(),
            |all, i| {
                let name = if i == 4 { "model".into() } else { format!("m{}", i + 1) };
                format!(
                    r#"{all}<mix name="x{i}" type="BSDF"><input name="fg" type="BSDF" nodename="metal"/><input name="bg" type="BSDF" nodename="m{i}"/></mix>
                       <mix name="{name}" type="BSDF"><input name="fg" type="BSDF" nodename="x{i}"/><input name="bg" type="BSDF" nodename="m{i}"/></mix>"#
                )
            },
        ),
    ] {
        assert!(bsdf(nodes).is_err(), "{nodes}");
    }
}

/// The mean of what many places next to each other show.
fn mean(graph: &MaterialX, view: Vec3, light: Vec3) -> Vec3 {
    let n = 20_000;
    (0..n)
        .map(|i| sample(graph, 0.3 + 1e-5 * i as f32).brdf(view, light))
        .sum::<Vec3>()
        / n as f32
}

#[test]
fn layers_apart_look_as_they_do_in_one_surface() {
    let stack = |weight: &str| {
        bsdf(&format!(
            r#"<dielectric_bsdf name="top" type="BSDF">
                 <input name="weight" type="float" value="{weight}"/>
                 <input name="roughness" type="vector2" value="0.1,0.1"/></dielectric_bsdf>
               <oren_nayar_diffuse_bsdf name="base" type="BSDF">
                 <input name="color" type="color3" value="0.8,0.4,0.1"/></oren_nayar_diffuse_bsdf>
               <layer name="model" type="BSDF"><input name="top" type="BSDF" nodename="top"/>
                 <input name="base" type="BSDF" nodename="base"/></layer>"#
        ))
        .unwrap()
    };
    let (one, two) = (stack("1"), stack("0.99999"));
    assert_eq!(one.0.sides[0].parts.len(), 1);
    assert_eq!(two.0.sides[0].parts.len(), 2);
    for light in [Vec3::Z, Vec3::new(0.6, 0., 0.8)] {
        let (a, b) = (mean(&one, Vec3::Z, light), mean(&two, Vec3::Z, light));
        // MaterialX takes only the direction of view into account.
        assert!(a.abs_diff_eq(b, 0.03 * a.x), "{a} {b}");
    }
}

#[test]
fn every_kind_of_mixture_adds_up() {
    let parts = r#"
        <oren_nayar_diffuse_bsdf name="a" type="BSDF"><input name="color" type="color3" value="0.8,0.2,0.1"/></oren_nayar_diffuse_bsdf>
        <burley_diffuse_bsdf name="b" type="BSDF"><input name="color" type="color3" value="0.1,0.6,0.3"/></burley_diffuse_bsdf>"#;
    let alone = |node: &str| {
        let graph = bsdf(&format!(
            r#"{parts}<multiply name="model" type="BSDF"><input name="in1" type="BSDF" nodename="{node}"/><input name="in2" type="float" value="1"/></multiply>"#
        ));
        mean(&graph.unwrap(), Vec3::Z, Vec3::new(0.6, 0., 0.8))
    };
    let (a, b) = (alone("a"), alone("b"));
    let of = |nodes: &str| {
        let graph = bsdf(&format!("{parts}{nodes}")).unwrap();
        assert_eq!(graph.0.surfaces().count(), 2);
        mean(&graph, Vec3::Z, Vec3::new(0.6, 0., 0.8))
    };
    let mixed = of(
        r#"<mix name="model" type="BSDF"><input name="bg" type="BSDF" nodename="a"/>
        <input name="fg" type="BSDF" nodename="b"/><input name="mix" type="float" value="0.3"/></mix>"#,
    );
    let close =
        |found: Vec3, right: Vec3| assert!(found.abs_diff_eq(right, 0.01), "{found} {right}");
    close(mixed, a.lerp(b, 0.3));
    let added = of(
        r#"<add name="sum" type="BSDF"><input name="in1" type="BSDF" nodename="a"/><input name="in2" type="BSDF" nodename="b"/></add>
        <multiply name="model" type="BSDF"><input name="in1" type="BSDF" nodename="sum"/><input name="in2" type="color3" value="0.5,0.9,0.2"/></multiply>"#,
    );
    close(added, (a + b) * Vec3::new(0.5, 0.9, 0.2));

    // Whole surfaces keep their own light and coverage.
    let graph = graph(
        r#"<standard_surface name="x" type="surfaceshader"><input name="specular" type="float" value="0"/>
             <input name="base_color" type="color3" value="1,0,0"/><input name="emission" type="float" value="2"/></standard_surface>
           <standard_surface name="y" type="surfaceshader"><input name="specular" type="float" value="0"/>
             <input name="base_color" type="color3" value="0,1,0"/><input name="opacity" type="color3" value="0.5,0.5,0.5"/></standard_surface>
           <mix name="z" type="surfaceshader"><input name="bg" type="surfaceshader" nodename="x"/>
             <input name="fg" type="surfaceshader" nodename="y"/><input name="mix" type="float" value="0.25"/></mix>
           <mix name="paint" type="surfaceshader"><input name="bg" type="surfaceshader" nodename="z"/>
             <input name="fg" type="surfaceshader" nodename="y"/><input name="mix" type="float" value="0.2"/></mix>"#,
    )
    .unwrap();
    assert!(graph.can_emit());
    let n = 20_000;
    let (mut color, mut light, mut cover) = (Vec3::ZERO, 0., 0.);
    for i in 0..n {
        let hit = sample(&graph, 0.3 + 1e-5 * i as f32);
        assert_eq!(hit.share, Vec3::ONE);
        color += hit.color / n as f32;
        light += hit.emission.x / n as f32;
        cover += hit.opacity / n as f32;
    }
    let first = 0.75 * 0.8;
    assert!(
        color.abs_diff_eq(Vec3::new(first, 1. - first, 0.), 0.01),
        "{color}"
    );
    assert!((light - 2. * first).abs() < 0.02, "{light}");
    assert!((cover - (0.5 + 0.5 * first)).abs() < 0.01, "{cover}");
}

#[test]
fn surface_models_reach_brushed_filmed_dispersing_and_scattering_surfaces() {
    let of = |kind: &str, inputs: &[(&str, &str, &str)]| {
        let inputs: String = inputs
            .iter()
            .map(|(name, t, value)| format!(r#"<input name="{name}" type="{t}" value="{value}"/>"#))
            .collect();
        let text = format!(r#"<{kind} name="paint" type="surfaceshader">{inputs}</{kind}>"#);
        sample(&graph(&text).unwrap(), 0.3)
    };
    let plain = of("standard_surface", &[]);
    assert!(plain.stretch.is_none() && plain.film.is_none() && plain.fuzz.is_none());
    assert!(plain.below.is_none() && plain.diffuse_bsdf.is_none() && plain.dispersion == 0.);

    let hit = of(
        "standard_surface",
        &[
            ("specular_roughness", "float", "0.5"),
            ("specular_anisotropy", "float", "0.75"),
            ("specular_rotation", "float", "0.25"),
            ("thin_film_thickness", "float", "400"),
            ("transmission_dispersion", "float", "40"),
            ("diffuse_roughness", "float", "0.3"),
            ("sheen", "float", "0.5"),
            ("sheen_color", "color3", "1,0.5,0"),
            ("subsurface", "float", "1"),
            ("subsurface_color", "color3", "0.8,0.8,0.8"),
            ("subsurface_radius", "color3", "1,0.5,0.25"),
            ("subsurface_scale", "float", "0.1"),
        ],
    );
    let (right, roughness) = crate::bsdf::Stretch::from_widths(-Vec3::Y, Vec2::new(0.5, 0.125));
    let found = hit.stretch.unwrap();
    assert!(found.along.abs_diff_eq(right.along, 1e-6), "{found:?}");
    assert!(found.widths.abs_diff_eq(right.widths, 1e-6), "{found:?}");
    assert!((hit.roughness - roughness).abs() < 1e-6);
    assert!(hit.film.is_some());
    assert_eq!(hit.dispersion, 0.5);
    let fuzz = hit.fuzz.unwrap();
    assert!(!fuzz.zeltner && fuzz.amount == 0.5 && fuzz.color == Vec3::new(1., 0.5, 0.));
    // The profile of a color of 0.8 is 1.05 times as narrow as its free path is long.
    let width = Vec3::new(0.1, 0.05, 0.025) / 1.05;
    assert_eq!(hit.below, crate::below::Below::spread(1., width));
    assert!(hit.color.abs_diff_eq(Vec3::splat(0.8), 1e-6));
    assert_eq!(hit.diffuse_bsdf.unwrap().model, Rough::Oren);

    let coated = of(
        "standard_surface",
        &[
            ("base_color", "color3", "0.5,0.5,0.5"),
            ("coat", "float", "0.5"),
            ("coat_color", "color3", "1,0.5,0"),
            ("coat_roughness", "float", "0.4"),
            ("coat_affect_color", "float", "1"),
            ("coat_affect_roughness", "float", "1"),
        ],
    );
    let deep = 0.5f32.powf(1.5);
    assert!(
        coated
            .color
            .abs_diff_eq(deep * Vec3::new(1., 0.75, 0.5), 1e-6)
    );
    assert!((coated.roughness - (0.2 + 0.8 * 0.2)).abs() < 1e-6);

    let hit = of(
        "open_pbr_surface",
        &[
            ("specular_roughness", "float", "0.5"),
            ("specular_roughness_anisotropy", "float", "0.5"),
            ("thin_film_weight", "float", "0.5"),
            ("transmission_dispersion_scale", "float", "0.5"),
            ("transmission_dispersion_abbe_number", "float", "40"),
            ("base_diffuse_roughness", "float", "1"),
            ("fuzz_weight", "float", "1"),
            ("subsurface_weight", "float", "0.25"),
        ],
    );
    let wide = 0.25 * (2f32 / 1.25).sqrt();
    let widths = hit.stretch.unwrap().widths;
    assert!(
        widths.abs_diff_eq(Vec2::new(wide, wide / 2.), 1e-6),
        "{widths}"
    );
    assert!(hit.film.is_some() && hit.fuzz.unwrap().zeltner);
    assert_eq!(hit.dispersion, 0.25);
    assert_eq!(hit.below.unwrap().share, 0.25);
    assert_eq!(hit.diffuse_bsdf.unwrap().model, Rough::Even);

    let hit = of(
        "gltf_pbr",
        &[
            ("roughness", "float", "0.5"),
            ("iridescence", "float", "1"),
            ("sheen_color", "color3", "0.2,0.4,0.1"),
            ("sheen_roughness", "float", "0.5"),
        ],
    );
    let fuzz = hit.fuzz.unwrap();
    assert!(hit.film.is_some() && fuzz.amount == 0.4 && fuzz.roughness == 0.25);
    assert!(fuzz.color.abs_diff_eq(Vec3::new(0.5, 1., 0.25), 1e-6));
}
