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
        self.c.emit(Op::Literal(Vec4::splat(value)))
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
                "base_diffuse_roughness",
                "specular_roughness_anisotropy",
                "transmission_depth",
                "transmission_scatter_anisotropy",
                "transmission_dispersion_scale",
                "subsurface_weight",
                "subsurface_scatter_anisotropy",
                "coat_roughness_anisotropy",
                "thin_film_weight",
            ],
            "float",
            &[0.],
        )?;
        self.defaults_only(&["transmission_dispersion_abbe_number"], "float", &[20.])?;
        self.defaults_only(&["subsurface_radius"], "float", &[1.])?;
        self.defaults_only(&["subsurface_color"], "color3", &[0.8; 3])?;
        self.defaults_only(&["subsurface_radius_scale"], "color3", &[1., 0.5, 0.25])?;
        self.defaults_only(&["transmission_scatter"], "color3", &[0.; 3])?;
        self.defaults_only(&["thin_film_thickness", "fuzz_roughness"], "float", &[0.5])?;
        self.defaults_only(&["thin_film_ior"], "float", &[1.4])?;
        self.defaults_only(&["coat_color", "fuzz_color"], "color3", &[1.; 3])?;
        if let Some(v) = self.inputs.remove("geometry_thin_walled")
            && (ty(v)? != "boolean" || v.attribute("value") != Some("false"))
        {
            return Err("geometry_thin_walled requires a thick surface (false)".into());
        }

        // Base darkening follows the library's OpenPBR to Standard Surface
        // translation for a neutral, isotropic coat with no subsurface lobe.
        let base = self.value("base_color", "color3", 0.8)?;
        let specular = self.scalar("specular_weight", 1.)?;
        let metalness = self.scalar("base_metalness", 0.)?;
        let coat = self.scalar("coat_weight", 0.)?;
        let darkening = self.scalar("coat_darkening", 1.)?;
        let ior = self.scalar("coat_ior", 1.6)?;
        let albedo = self.c.emit(Op::Ternary(
            base,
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
        let color = self
            .c
            .emit(Op::Binary(base, attenuation, two(|a, b| a * b, "a * b")))?;
        Ok(Surface {
            unlit: false,
            base: self.scalar("base_weight", 1.)?,
            color,
            metalness,
            specular,
            diffuse: None,
            specular_f0: None,
            specular_color: self.value("specular_color", "color3", 1.)?,
            roughness: self.scalar("specular_roughness", 0.3)?,
            ior: self.scalar("specular_ior", 1.5)?,
            transmission: self.scalar("transmission_weight", 0.)?,
            transmission_color: self.value("transmission_color", "color3", 1.)?,
            coat,
            coat_roughness: self.scalar("coat_roughness", 0.)?,
            sheen: self.scalar("fuzz_weight", 0.)?,
            emission: self.scalar("emission_luminance", 0.)?,
            emission_color: self.value("emission_color", "color3", 1.)?,
            opacity: self.scalar("geometry_opacity", 1.)?,
            normal: self.optional_normal("geometry_normal")?,
            occlusion: None,
        })
    }

    fn gltf(&mut self) -> Result<Surface> {
        self.defaults_only(
            &[
                "iridescence",
                "sheen_roughness",
                "thickness",
                "anisotropy_strength",
                "anisotropy_rotation",
            ],
            "float",
            &[0.],
        )?;
        self.defaults_only(&["iridescence_ior"], "float", &[1.3])?;
        self.defaults_only(&["iridescence_thickness"], "float", &[100.])?;
        self.defaults_only(&["sheen_color"], "color3", &[0.; 3])?;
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
        Ok(Surface {
            unlit: false,
            base: self.constant(1.)?,
            color: self.value("base_color", "color3", 1.)?,
            metalness: self.scalar("metallic", 1.)?,
            specular: self.scalar("specular", 1.)?,
            diffuse: None,
            specular_f0: None,
            specular_color: self.value("specular_color", "color3", 1.)?,
            roughness: self.scalar("roughness", 1.)?,
            ior: self.scalar("ior", 1.5)?,
            transmission: self.scalar("transmission", 0.)?,
            transmission_color: self.constant(1.)?,
            coat: self.scalar("clearcoat", 0.)?,
            coat_roughness: self.scalar("clearcoat_roughness", 0.)?,
            sheen: self.constant(0.)?,
            emission: self.scalar("emissive_strength", 1.)?,
            emission_color: self.value("emissive", "color3", 0.)?,
            opacity,
            normal: self.optional_normal("normal")?,
            occlusion: Some(self.scalar("occlusion", 1.)?),
        })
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
            unlit: false,
            base: self.constant(1.)?,
            color: self.value("diffuseColor", "color3", 0.18)?,
            metalness: self.scalar("metallic", 0.)?,
            specular: self.constant(1.)?,
            diffuse: None,
            specular_f0: None,
            specular_color: self.constant(1.)?,
            roughness: self.scalar("roughness", 0.5)?,
            ior: self.scalar("ior", 1.5)?,
            transmission,
            transmission_color: self.constant(1.)?,
            coat: self.scalar("clearcoat", 0.)?,
            coat_roughness: self.scalar("clearcoatRoughness", 0.01)?,
            sheen: self.constant(0.)?,
            emission: self.constant(1.)?,
            emission_color: self.value("emissiveColor", "color3", 0.)?,
            opacity,
            normal,
            occlusion: Some(self.scalar("occlusion", 1.)?),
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
            ("open_pbr_surface", "thin_film_weight", "float", "0.5"),
            ("open_pbr_surface", "base_color", "float", "0.5"),
            ("UsdPreviewSurface", "useSpecularWorkflow", "integer", "1"),
            ("gltf_pbr", "alpha_mode", "integer", "3"),
            ("gltf_pbr", "iridescence", "float", "0.2"),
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
