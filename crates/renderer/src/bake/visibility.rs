//! Finite-radius, cosine-weighted accessibility using the ordinary shadow
//! response, independent of lighting and the output color primaries.
use super::*;

impl BakedLightmap {
    /// Optional per-texel XYZ bent normal in world space and ambient visibility
    /// (1 open, 0 blocked), including gutters. Unused texels remain zero.
    pub fn visibility(&self) -> Option<&[[f32; 4]]> {
        self.visibility.as_deref()
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Sum {
    normal: DVec3,
    direction: DVec3,
    open: f64,
}

impl Sum {
    pub(super) fn add(
        &mut self,
        studio: &Studio,
        hit: &Hit,
        distance: f32,
        mut random: Random,
        opposite: bool,
    ) {
        let n = hit.normal;
        self.normal += n.as_dvec3();
        // Pair directions at opposite azimuths. In open space the tangential
        // components cancel on a flat surface even at two samples per texel.
        let mut dir = random.cosine_hemisphere(n);
        if opposite {
            dir = 2. * n.dot(dir) * n - dir;
        }
        if !hit.reflects(dir) {
            return;
        }
        let pass = studio.transmission(hit.position + hit.offset_normal, dir, distance, 0.);
        let rgb = studio.working_space.transform_to(ColorSpace::Rec709) * pass;
        let amount = rgb.dot(Vec3::new(0.2126, 0.7152, 0.0722)).clamp(0., 1.) as f64;
        self.open += amount;
        self.direction += dir.as_dvec3() * amount;
    }

    pub(super) fn finish(&self, samples: u32) -> Result<[f32; 4], String> {
        let direction = self
            .direction
            .try_normalize()
            .or_else(|| self.normal.try_normalize())
            .unwrap_or(DVec3::ZERO);
        let result = direction
            .as_vec3()
            .extend((self.open / f64::from(samples)) as f32);
        if !result.is_finite() {
            return Err("Non-finite ambient visibility".into());
        }
        Ok(result.to_array())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::plane;
    use super::*;

    // A square receiver covered by a ceiling at h=0.5. The ceiling spans
    // every possible hit within the unit test radius, or starts at x=0.5.
    fn scene(half: bool, opacity: f32) -> Renderer {
        let mut ceiling = plane(2, 0.5);
        for p in &mut ceiling.positions {
            p[0] = p[0] * 4. + if half { 0.5 } else { -1.5 };
            p[1] = p[1] * 4. - 1.5;
        }
        ceiling.material = 1;
        Renderer::new(
            Scene {
                meshes: vec![plane(1, 0.), ceiling],
                materials: vec![
                    Material::default(),
                    Material {
                        base_color: [1., 1., 1., opacity],
                        alpha_mode: AlphaMode::Blend,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
            Lights {
                environment: [0.2, 0.4, 0.6],
                sources: vec![],
            },
        )
        .unwrap()
    }

    fn options() -> BakeSettings {
        BakeSettings {
            object: 1,
            width: 1,
            height: 1,
            padding: 0,
            bounces: 0,
            samples: 16384,
            ao_distance: Some(1.),
            ..Default::default()
        }
    }

    #[test]
    fn finite_radius_and_transparency_match_projected_solid_angle() {
        // For a complete ceiling, blocked directions have cos(theta)>h/r.
        // Under cosine weighting their probability is 1-(h/r)^2.
        for opacity in [1., 0.5] {
            let map = scene(false, opacity)
                .bake(&options(), |_, _| true)
                .unwrap()
                .unwrap();
            let sample = Vec4::from(map.visibility().unwrap()[0]);
            let expected = 1. - 0.75 * opacity;
            assert!((sample.w - expected).abs() < 0.015, "{sample}");
            assert!(sample.truncate().abs_diff_eq(Vec3::Z, 1e-5));
        }
        let near = BakeSettings {
            ao_distance: Some(0.25),
            samples: 2,
            ..options()
        };
        let map = scene(false, 1.).bake(&near, |_, _| true).unwrap().unwrap();
        assert!(Vec4::from(map.visibility().unwrap()[0]).abs_diff_eq(Vec3::Z.extend(1.), 1e-5));
        for radius in [0., -1., f32::INFINITY, f32::NAN] {
            assert!(
                BakeSettings {
                    ao_distance: Some(radius),
                    ..options()
                }
                .validate()
                .is_err()
            );
        }
    }

    #[test]
    fn bent_normal_faces_the_open_side_without_changing_light_paths() {
        let mut renderer = scene(true, 1.);
        let mut job = options();
        let map = renderer.bake(&job, |_, _| true).unwrap().unwrap();
        let sample = Vec4::from(map.visibility().unwrap()[0]);
        assert!((sample.truncate().length() - 1.).abs() < 1e-5);
        assert!(
            sample.x < -0.15 && sample.y.abs() < 0.03 && sample.z > 0.8,
            "{sample}"
        );
        assert!((sample.w - 0.625).abs() < 0.015, "{sample}");
        job.ao_distance = None;
        let reference = renderer.bake(&job, |_, _| true).unwrap().unwrap();
        assert_eq!(map.paths(), reference.paths());
        assert_eq!(map.pixels(), reference.pixels());
        assert!(reference.visibility().is_none());
    }

    #[test]
    fn visibility_is_untransformed_and_copied_to_exr_gutters_with_optional_axes() {
        let mut renderer = scene(true, 1.);
        let layout = renderer
            .atlas(&AtlasSettings {
                objects: vec![1],
                width: 6,
                height: 6,
                padding: 1,
                texels_per_meter: Some(4.),
                ..Default::default()
            })
            .unwrap();
        let mut reference = None;
        for directional in [false, true] {
            let job = BakeSettings {
                object: 0,
                samples: 128,
                directional,
                output_space: if directional {
                    ColorSpace::AcesCg
                } else {
                    ColorSpace::Rec709
                },
                ..options()
            };
            let map = renderer
                .bake_atlas(&layout, &job, |_, _| true)
                .unwrap()
                .unwrap();
            let samples = map.visibility().unwrap();
            assert_eq!(samples[0], samples[7]);
            assert_eq!(map.coverage()[0], 0.);
            if let Some(previous) = reference {
                assert_eq!(samples, previous);
            }
            reference = Some(samples.to_vec());
            use exr::prelude::{ReadChannels, ReadLayers, read};
            let image = read()
                .no_deep_data()
                .largest_resolution_level()
                .all_channels()
                .first_valid_layer()
                .all_attributes()
                .from_buffered(std::io::Cursor::new(map.exr().unwrap()))
                .unwrap();
            let channels = &image.layer_data.channel_data.list;
            assert_eq!(channels.len(), if directional { 17 } else { 8 });
            for (i, name) in ["bentNormal.X", "bentNormal.Y", "bentNormal.Z", "AO"]
                .into_iter()
                .enumerate()
            {
                let channel = channels
                    .iter()
                    .find(|c| c.name.to_string() == name)
                    .unwrap();
                let exr::image::FlatSamples::F32(values) = &channel.sample_data else {
                    panic!("Expected float values")
                };
                assert_eq!(values.len(), samples.len());
                for (v, p) in values.iter().zip(samples) {
                    assert_eq!(*v, p[i]);
                }
            }
        }
    }
}
