//! MaterialX 1.39.4 bxdf library terminals lowered to the renderer's common
//! layered BSDF. Restrict inputs that need lobes absent from this BSDF.
use super::*;

impl<'a> Ports<'a, '_> {
    pub(super) fn additional_surface(&mut self) -> Result<Surface> {
        let (definition, version) = match tag(self.node) {
            "open_pbr_surface" => ("ND_open_pbr_surface_surfaceshader", "1.1"),
            "gltf_pbr" => ("ND_gltf_pbr_surfaceshader", "2.0.1"),
            "UsdPreviewSurface" => ("ND_UsdPreviewSurface_surfaceshader", "2.6"),
            _ => return Err("unknown surface model".into()),
        };
        if self
            .node
            .attribute("nodedef")
            .is_some_and(|v| v != definition)
            || self.node.attribute("version").is_some_and(|v| v != version)
        {
            return Err(format!("expected {definition} version {version}"));
        }
        match tag(self.node) {
            "open_pbr_surface" => self.open_pbr(),
            "gltf_pbr" => self.gltf(),
            _ => self.usd(),
        }
    }

    // Do not discard linked controls on the strength of an exporter default.
    pub(super) fn defaults_only(&mut self, ids: &[&str], t: &str, expected: &[f32]) -> Result<()> {
        for &id in ids {
            if let Some(port) = self.inputs.remove(id) {
                let value = port.attribute("value").unwrap_or("");
                if ty(port)? != t
                    || !value
                        .split(',')
                        .map(|s| s.trim().parse::<f32>().ok())
                        .eq(expected.iter().copied().map(Some))
                {
                    return Err(format!(
                        "{} supports only the literal default for {id}",
                        tag(self.node)
                    ));
                }
            }
        }
        Ok(())
    }

    fn mode(&mut self, id: &str, max: u32) -> Result<u32> {
        let Some(port) = self.inputs.remove(id) else {
            return Ok(0);
        };
        let mode = port.attribute("value").and_then(|v| v.trim().parse().ok());
        mode.filter(|v| ty(port).ok() == Some("integer") && *v <= max)
            .ok_or_else(|| format!("expected literal integer {id} in 0..={max}"))
    }

    pub(super) fn scalar(&mut self, id: &str, value: f32) -> Result<Slot> {
        self.value(id, "float", value)
    }

    pub(super) fn constant(&mut self, value: f32) -> Result<Slot> {
        let value = Vec4::splat(value);
        if matches!(ty(self.node)?, "surfaceshader" | "BSDF") {
            return self.shared(value);
        }
        self.c.emit(Op::Literal(value))
    }

    pub(super) fn optional_normal(&mut self, id: &str) -> Result<Option<Slot>> {
        self.inputs
            .contains_key(id)
            .then(|| self.value(id, "vector3", 0.))
            .transpose()
    }

    fn open_pbr(&mut self) -> Result<Surface> {
        self.defaults_only(
            &[
                "transmission_depth",
                "transmission_scatter_anisotropy",
                "subsurface_scatter_anisotropy",
                "coat_roughness_anisotropy",
            ],
            "float",
            &[0.],
        )?;
        self.defaults_only(&["transmission_scatter"], "color3", &[0.; 3])?;
        if let Some(v) = self.inputs.remove("geometry_thin_walled")
            && (ty(v)? != "boolean" || v.attribute("value") != Some("false"))
        {
            return Err("geometry_thin_walled requires a thick surface (false)".into());
        }

        let base = self.value("base_color", "color3", 0.8)?;
        let specular = self.scalar("specular_weight", 1.)?;
        let metalness = self.scalar("base_metalness", 0.)?;
        let coat = self.scalar("coat_weight", 0.)?;
        let darkening = self.scalar("coat_darkening", 1.)?;
        let ior = self.scalar("coat_ior", 1.6)?;
        let normal = self.optional_normal("geometry_normal")?;
        let share = self.scalar("subsurface_weight", 0.)?;
        let below_color = self.value("subsurface_color", "color3", 0.8)?;
        let radius = self.scalar("subsurface_radius", 1.)?;
        let radii = self.input(
            "subsurface_radius_scale",
            "color3",
            Op::Literal(Vec4::new(1., 0.5, 0.25, 0.)),
        )?;
        let below = self.spread(share, below_color, [radii, radius])?;
        let base_weight = self.scalar("base_weight", 1.)?;
        let metal = self.product(base, base_weight)?;
        // `opaque` is without its weight, which the darkening below leaves out.
        let (mut color, mut opaque) = (metal, base);
        if below.is_some() {
            for (bare, out) in [(metal, &mut color), (base, &mut opaque)] {
                let mixed = self.c.emit(Op::Ternary(
                    bare,
                    below_color,
                    share,
                    three(|a, b, t| a.lerp(b, t.x), "mix(a, b, c.x)"),
                ))?;
                *out = self.c.emit(Op::Ternary(
                    mixed,
                    bare,
                    metalness,
                    three(
                        |a, b, t| a.lerp(b, t.x.clamp(0., 1.)),
                        "mix(a, b, clamp(c.x, 0.0, 1.0))",
                    ),
                ))?;
            }
        }
        let albedo = self.c.emit(Op::Ternary(
            opaque,
            specular,
            metalness,
            three(
                |c, s, m| c * (1. + m.x * (s.x - 1.)),
                "a * (1.0 + c.x * (b.x - 1.0))",
            ),
        ))?;
        let weight = self
            .c
            .emit(Op::Binary(coat, darkening, two(|a, b| a * b, "a * b")))?;
        let attenuation = self.c.emit(Op::Ternary(
            albedo,
            ior,
            weight,
            three(
                |albedo, n, w| {
                    let eta = n.x.max(1.);
                    let f0 = ((eta - 1.) / (eta + 1.)).powi(2);
                    let k = 1. - (1. - f0) / (eta * eta);
                    let relative =
                        (1. - k) / (Vec4::ONE - k * albedo).max(Vec4::splat(f32::EPSILON));
                    Vec4::ONE.lerp(relative, w.x.clamp(0., 1.))
                },
                "under_coat(a, b.x, c.x)",
            ),
        ))?;
        let color = self.product(color, attenuation)?;
        let mut roughness = self.scalar("specular_roughness", 0.3)?;
        let coat_roughness = self.scalar("coat_roughness", 0.)?;
        if !self.is_nothing(coat) {
            // A rough coat blurs the highlight of what it covers.
            roughness = self.c.emit(Op::Ternary(
                roughness,
                coat_roughness,
                coat,
                three(
                    |r, c, t| {
                        let wide = (2. * c.x.powi(4) + r.x.powi(4)).min(1.).powf(0.25);
                        Vec4::splat(r.x + (wide - r.x) * t.x)
                    },
                    "vec4f(mix(a.x, sqrt(sqrt(min(2.0 * b.x * b.x * b.x * b.x + a.x * a.x * a.x * a.x, 1.0))), c.x))",
                ),
            ))?;
        }
        let stretch = self.stretch(
            ["specular_roughness_anisotropy", "geometry_tangent"],
            None,
            roughness,
            normal,
            two(
                |r, a| {
                    let across = 1. - a.x;
                    let along = r.x * r.x * (2. / (1. + across * across)).sqrt();
                    pair(Vec2::new(along, across * along))
                },
                "vec4f(vec2f(1.0, 1.0 - b.x) * (a.x * a.x * sqrt(2.0 / (1.0 + (1.0 - b.x) * (1.0 - b.x)))), 0.0, 0.0)",
            ),
        )?;
        let grained = self.scalar("base_diffuse_roughness", 0.)?;
        let fibers = self.scalar("fuzz_weight", 0.)?;
        let fiber_color = self.value("fuzz_color", "color3", 1.)?;
        let fiber_roughness = self.scalar("fuzz_roughness", 0.5)?;
        let scale = self.scalar("transmission_dispersion_scale", 0.)?;
        let abbe = self.scalar("transmission_dispersion_abbe_number", 20.)?;
        let dispersion = if self.is_nothing(scale) {
            None
        } else {
            Some(self.c.emit(Op::Binary(
                scale,
                abbe,
                two(
                    |scale, abbe| Vec4::splat(20. * scale.x / abbe.x.max(1.)),
                    "vec4f(20.0 * a.x / max(b.x, 1.0))",
                ),
            ))?)
        };
        let tint = self.coat_tint("coat_color", coat)?;
        let mut surface = Surface {
            base: self.constant(1.)?,
            color,
            metalness,
            specular,
            diffuse: (!self.is_nothing(grained)).then_some(Diffuse {
                model: Rough::Even,
                roughness: grained,
                standalone: false,
            }),
            specular_color: self.value("specular_color", "color3", 1.)?,
            roughness,
            ior: self.scalar("specular_ior", 1.5)?,
            transmission: self.scalar("transmission_weight", 0.)?,
            transmission_color: self.value("transmission_color", "color3", 1.)?,
            coat,
            coat_roughness,
            fuzz: self.fuzz(fibers, fiber_color, fiber_roughness, true),
            emission: self.scalar("emission_luminance", 0.)?,
            emission_color: self.value("emission_color", "color3", 1.)?,
            opacity: self.scalar("geometry_opacity", 1.)?,
            normal,
            stretch,
            film: self.film(
                Some("thin_film_weight"),
                ("thin_film_thickness", 0.5, 1000.),
                ("thin_film_ior", 1.4),
            )?,
            dispersion,
            below,
            ..Surface::default()
        };
        self.cover(&mut surface, tint)?;
        Ok(surface)
    }

    fn gltf(&mut self) -> Result<Surface> {
        self.defaults_only(&["thickness"], "float", &[0.])?;
        self.defaults_only(&["attenuation_color"], "color3", &[1.; 3])?;
        let alpha = self.scalar("alpha", 1.)?;
        let threshold = self.scalar("alpha_cutoff", 0.5)?;
        let opacity = match self.mode("alpha_mode", 2)? {
            0 => self.constant(1.)?,
            1 => self.c.emit(Op::Binary(
                alpha,
                threshold,
                two(
                    |a, t| {
                        if a.x >= t.x { Vec4::ONE } else { Vec4::ZERO }
                    },
                    "vec4f(select(0.0, 1.0, a.x >= b.x))",
                ),
            ))?,
            _ => alpha,
        };
        let normal = self.optional_normal("normal")?;
        let roughness = self.scalar("roughness", 1.)?;
        let stretch = self.stretch(
            ["anisotropy_strength", "tangent"],
            Some(("anisotropy_rotation", -180. / std::f32::consts::PI)),
            roughness,
            normal,
            two(
                |r, a| {
                    let width = r.x * r.x;
                    pair(Vec2::new(width + (1. - width) * a.x * a.x, width))
                },
                "vec4f(mix(a.x * a.x, 1.0, b.x * b.x), a.x * a.x, 0.0, 0.0)",
            ),
        )?;
        let fiber_color = self.value("sheen_color", "color3", 0.)?;
        let fiber_roughness = self.scalar("sheen_roughness", 0.)?;
        let fiber_roughness = self.product(fiber_roughness, fiber_roughness)?;
        let full = self.constant(1.)?;
        let fuzz = if self.is_nothing(fiber_color)
            && matches!(self.c.code[fiber_color].op, Op::Literal(v) if v.truncate() == Vec3::ZERO)
        {
            None
        } else {
            let brightest = self.c.emit(Op::Unary(
                fiber_color,
                one(
                    |v| Vec4::splat(v.truncate().max_element()),
                    "vec4f(max(a.x, max(a.y, a.z)))",
                ),
            ))?;
            let hue = self.c.emit(Op::Binary(
                fiber_color,
                brightest,
                two(|v, m| v / m.x.max(1e-6), "a / max(b.x, 1e-6)"),
            ))?;
            self.fuzz(brightest, hue, fiber_roughness, false)
        };
        let base_color = self.value("base_color", "color3", 1.)?;
        Ok(Surface {
            base: full,
            color: base_color,
            metalness: self.scalar("metallic", 1.)?,
            specular: self.scalar("specular", 1.)?,
            specular_color: self.value("specular_color", "color3", 1.)?,
            roughness,
            ior: self.scalar("ior", 1.5)?,
            transmission: self.scalar("transmission", 0.)?,
            transmission_color: base_color,
            coat: self.scalar("clearcoat", 0.)?,
            coat_roughness: self.scalar("clearcoat_roughness", 0.)?,
            fuzz,
            emission: self.scalar("emissive_strength", 1.)?,
            emission_color: self.value("emissive", "color3", 0.)?,
            opacity,
            normal,
            occlusion: Some(self.scalar("occlusion", 1.)?),
            stretch,
            film: self.film(
                Some("iridescence"),
                ("iridescence_thickness", 100., 1.),
                ("iridescence_ior", 1.3),
            )?,
            dispersion: self.optional("dispersion")?,
            ..Surface::default()
        })
    }

    /// As in glTF, 20 divided by the Abbe number.
    fn optional(&mut self, id: &str) -> Result<Option<Slot>> {
        self.inputs
            .contains_key(id)
            .then(|| self.scalar(id, 0.))
            .transpose()
    }

    fn usd(&mut self) -> Result<Surface> {
        self.mode("useSpecularWorkflow", 0)?;
        self.defaults_only(&["specularColor"], "color3", &[0.; 3])?;
        self.defaults_only(&["displacement"], "float", &[0.])?;
        let raw = self.scalar("opacity", 1.)?;
        let threshold = self.scalar("opacityThreshold", 0.)?;
        let presence = self.mode("opacityMode", 1)? == 1;
        let cutout = self.c.emit(Op::Binary(
            raw,
            threshold,
            two(
                |a, t| {
                    if a.x >= t.x { Vec4::ONE } else { Vec4::ZERO }
                },
                "vec4f(select(0.0, 1.0, a.x >= b.x))",
            ),
        ))?;
        let opacity = if presence {
            self.c.emit(Op::Binary(
                raw,
                cutout,
                two(
                    |a, c| {
                        if a.x == 0. { Vec4::ZERO } else { c }
                    },
                    "select(b, vec4f(0.0), a.x == 0.0)",
                ),
            ))?
        } else {
            cutout
        };
        let transmission = self.c.emit(Op::Binary(
            raw,
            threshold,
            two(
                |a, t| {
                    if t.x > 0. { Vec4::ZERO } else { Vec4::ONE - a }
                },
                "select(1.0 - a, vec4f(0.0), b.x > 0.0)",
            ),
        ))?;
        // USD uses a signed tangent normal. Avoid creating a UV requirement
        // when an exporter writes the flat default on an untextured mesh.
        let normal = if self
            .inputs
            .get("normal")
            .and_then(|n| n.attribute("value"))
            .is_some_and(|s| {
                s.split(',').map(|v| v.trim().parse::<f32>().ok()).eq([
                    Some(0.),
                    Some(0.),
                    Some(1.),
                ])
            }) {
            self.defaults_only(&["normal"], "vector3", &[0., 0., 1.])?;
            None
        } else if let Some(n) = self.optional_normal("normal")? {
            let encoded = self
                .c
                .emit(Op::Unary(n, one(|v| v * 0.5 + 0.5, "a * 0.5 + 0.5")))?;
            let scale = self.constant(1.)?;
            Some(self.c.emit(Op::NormalMap(encoded, scale))?)
        } else {
            None
        };
        Ok(Surface {
            base: self.constant(1.)?,
            color: self.value("diffuseColor", "color3", 0.18)?,
            metalness: self.scalar("metallic", 0.)?,
            specular: self.constant(1.)?,
            specular_color: self.constant(1.)?,
            roughness: self.scalar("roughness", 0.5)?,
            ior: self.scalar("ior", 1.5)?,
            transmission,
            transmission_color: self.constant(1.)?,
            coat: self.scalar("clearcoat", 0.)?,
            coat_roughness: self.scalar("clearcoatRoughness", 0.01)?,
            emission: self.constant(1.)?,
            emission_color: self.value("emissiveColor", "color3", 0.)?,
            opacity,
            normal,
            occlusion: Some(self.scalar("occlusion", 1.)?),
            ..Surface::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materialx::tests::sample;

    fn material(tag: &str, inputs: &str) -> Result<MaterialX> {
        MaterialX::parse(
            &format!(
                r#"<materialx version="1.39">
          <constant name="amount" type="float"><input name="value" type="float" value="0.25"/></constant>
          <{tag} name="paint" type="surfaceshader">{inputs}</{tag}>
          <surfacematerial name="M" type="material">
            <input name="surfaceshader" type="surfaceshader" nodename="paint"/>
          </surfacematerial></materialx>"#
            ),
            None,
        )
    }

    #[test]
    fn open_pbr_defaults_and_linked_controls_reach_the_common_bsdf() {
        let s = sample(&material("open_pbr_surface", "").unwrap(), 0.4);
        assert_eq!(s.color, Vec3::splat(0.8));
        assert_eq!(s.roughness, 0.3);
        assert!(s.dielectric_f0.abs_diff_eq(Vec3::splat(0.04), 1e-6));
        let m = material(
            "open_pbr_surface",
            r#"
          <input name="base_weight" type="float" nodename="amount"/>
          <input name="base_color" type="color3" value="0.8,0.4,0.2"/>
          <input name="geometry_opacity" type="float" nodename="amount"/>
          <input name="emission_luminance" type="float" value="10"/>
          <input name="emission_color" type="color3" value="0.25,0.5,0"/>
          <input name="base_metalness" type="float" nodename="amount"/>
          <input name="specular_roughness" type="float" nodename="amount"/>"#,
        )
        .unwrap();
        let s = sample(&m, 0.4);
        assert_eq!(s.color, Vec3::new(0.2, 0.1, 0.05));
        assert_eq!(s.emission, Vec3::new(2.5, 5., 0.));
        assert!((s.opacity - 0.25).abs() < 1e-6);
        assert_eq!(s.metallic, 0.25);
        assert_eq!(s.roughness, 0.25);
    }

    #[test]
    fn gltf_coverage_mask_keeps_the_cutoff_and_blend_keeps_fractional_alpha() {
        for (mode, cutoff, expected) in
            [(0, 0.5, 1.), (1, 0.25, 1.), (1, 0.251, 0.), (2, 0.5, 0.25)]
        {
            let m = material(
                "gltf_pbr",
                &format!(
                    r#"
             <input name="alpha_mode" type="integer" value="{mode}"/>
             <input name="alpha" type="float" nodename="amount"/>
             <input name="alpha_cutoff" type="float" value="{cutoff}"/>
             <input name="occlusion" type="float" nodename="amount"/>"#
                ),
            )
            .unwrap();
            let hit = sample(&m, 0.25);
            assert!((hit.opacity - expected).abs() < 1e-6);
            assert_eq!(hit.occlusion, 0.25);
            assert_eq!(hit.metallic, 1.);
        }
    }

    #[test]
    fn usd_distinguishes_cutouts_from_transparent_surfaces() {
        for (threshold, opacity, glass) in [(0., 1., 0.75), (0.25, 1., 0.), (0.5, 0., 0.)] {
            let m = material(
                "UsdPreviewSurface",
                &format!(
                    r#"
                <input name="normal" type="vector3" value="0, 0, 1"/>
                <input name="opacity" type="float" nodename="amount"/>
                <input name="opacityThreshold" type="float" value="{threshold}"/>"#
                ),
            )
            .unwrap();
            assert!(!m.requires_uv());
            let hit = sample(&m, 0.2);
            assert_eq!(hit.glass, glass);
            assert!((hit.opacity - opacity).abs() < 1e-6);
            assert_eq!(hit.color, Vec3::splat(0.18));
        }
    }

    #[test]
    fn incompatible_terminals_fail_before_shading() {
        for (tag, port, t, value) in [
            ("open_pbr_surface", "transmission_depth", "float", "0.5"),
            ("open_pbr_surface", "base_color", "float", "0.5"),
            ("UsdPreviewSurface", "useSpecularWorkflow", "integer", "1"),
            ("gltf_pbr", "alpha_mode", "integer", "3"),
            ("gltf_pbr", "thickness", "float", "0.2"),
        ] {
            assert!(
                material(
                    tag,
                    &format!(r#"<input name="{port}" type="{t}" value="{value}"/>"#)
                )
                .is_err()
            );
        }
        assert!(MaterialX::parse(r#"<materialx version="1.39"><open_pbr_surface name="bad" type="surfaceshader" version="2.0"/></materialx>"#,None).is_err());
    }
}
