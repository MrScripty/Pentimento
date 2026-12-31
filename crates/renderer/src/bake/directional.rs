//! For the set of directions visible at bake time, integrate RGB radiance
//! times the incoming world vector, divided by π. Its projection onto the
//! receiver normal is the ordinary diffuse bake, with three signed color
//! coefficients available to the runtime for small changes in orientation.
use super::*;

/// Cosine sampling would divide by a vanishing density near the horizon,
/// giving tangent coefficients unbounded variance even for a constant sky.
pub(super) fn hemisphere(normal: Vec3, jitter: Vec2) -> Vec3 {
    let (a, b) = normal.any_orthonormal_pair();
    let z = 1. - jitter.x;
    let (s, c) = (TAU * jitter.y).sin_cos();
    normal * z + (a * c + b * s) * (1. - z * z).sqrt()
}

pub(super) fn record(axes: &mut [DVec3; 3], direction: Vec3, flux: Vec3) {
    for (axis, weight) in axes.iter_mut().zip(direction.to_array()) {
        *axis += flux.as_dvec3() * f64::from(weight);
    }
}

impl BakedLightmap {
    /// Optional signed world X, Y and Z coefficients, each an RGB triplet in
    /// the output primaries. Same storage order and gutters as [Self::pixels].
    /// Given a unit world normal n, evaluate X*n.x + Y*n.y + Z*n.z. The
    /// approximation keeps the original visible hemisphere fixed.
    pub fn directions(&self) -> Option<&[[[f32; 3]; 3]]> {
        self.directions.as_deref()
    }

    pub(super) fn directional_exr(&self, axes: &[[[f32; 3]; 3]]) -> Result<Vec<u8>, String> {
        use exr::prelude::{Encoding, Image, SpecificChannels, Vec2 as Position};
        painting::memory::room_for(self.pixels.len() as u64 * 156).map_err(|e| e.to_string())?;
        let size = (self.width as usize, self.height as usize);
        let channels = SpecificChannels::build()
            .with_channel("R")
            .with_channel("G")
            .with_channel("B")
            .with_channel("coverage")
            .with_channel("axisX.R")
            .with_channel("axisX.G")
            .with_channel("axisX.B")
            .with_channel("axisY.R")
            .with_channel("axisY.G")
            .with_channel("axisY.B")
            .with_channel("axisZ.R")
            .with_channel("axisZ.G")
            .with_channel("axisZ.B")
            .with_pixel_fn(|p: Position<usize>| {
                let i = p.y() * size.0 + p.x();
                let [r, g, b] = self.pixels[i];
                let [[xr, xg, xb], [yr, yg, yb], [zr, zg, zb]] = axes[i];
                (
                    r,
                    g,
                    b,
                    self.coverage[i],
                    xr,
                    xg,
                    xb,
                    yr,
                    yg,
                    yb,
                    zr,
                    zg,
                    zb,
                )
            });

        self.encode(&mut Image::from_encoded_channels(
            size,
            Encoding::SMALL_LOSSLESS,
            channels,
        ))
    }
}

#[cfg(test)]
mod checks {
    use super::super::tests::plane;
    use super::*;

    fn fixture(blocker: bool, sky: f32) -> Renderer {
        let mut meshes = vec![plane(7, 0.)];
        if blocker {
            let mut shade = plane(8, 0.25);
            for p in &mut shade.positions {
                for c in &mut p[..2] {
                    *c = 3. * *c - 1.;
                }
            }
            meshes.push(shade);
        }
        let lamp = |direction: [f32; 3], color: Vec3| Light::Directional {
            direction,
            color: color.to_array(),
            intensity: PI,
            shadows: true,
        };
        Renderer::new(
            Scene {
                meshes,
                materials: vec![Material::default()],
                ..Default::default()
            },
            Lights {
                environment: [sky; 3],
                sources: vec![
                    lamp([0.6, 0., 0.8], Vec3::X),
                    lamp([0., -0.8, 0.6], Vec3::Y),
                ],
            },
        )
        .unwrap()
    }

    #[test]
    fn signed_rgb_axes_match_tilted_receivers_and_survive_exr_and_padding() {
        let mut renderer = fixture(false, 0.);
        let settings = BakeSettings {
            directional: true,
            samples: 1,
            output_space: ColorSpace::AcesCg,
            ..Default::default()
        };
        let layout = renderer
            .atlas(&AtlasSettings {
                width: 8,
                height: 8,
                padding: 2,
                texels_per_meter: Some(4.),
                ..Default::default()
            })
            .unwrap();
        let map = renderer
            .bake_atlas(&layout, &settings, |_, _| true)
            .unwrap()
            .unwrap();
        let matrix = settings.output_space.from_rec709();
        let axes = map.directions().unwrap();
        assert_eq!(map.paths(), 16);
        assert_eq!(map.coverage()[0], 0.);
        for (i, &coefficients) in axes.iter().enumerate() {
            let [x, y, z] = coefficients.map(Vec3::from);
            assert!(z.abs_diff_eq(Vec3::from(map.pixels()[i]), 1e-5));
            for n in [Vec3::Z, Vec3::new(-0.3, 0.4, 0.8660254)] {
                let expected =
                    matrix * Vec3::new(0.6 * n.x + 0.8 * n.z, -0.8 * n.y + 0.6 * n.z, 0.);
                assert!((x * n.x + y * n.y + z * n.z).abs_diff_eq(expected, 1e-5));
            }
        }
        use exr::prelude::{ReadChannels, ReadLayers, read};
        let image = read()
            .no_deep_data()
            .largest_resolution_level()
            .all_channels()
            .first_valid_layer()
            .all_attributes()
            .from_buffered(std::io::Cursor::new(map.exr().unwrap()))
            .unwrap();
        assert_eq!(
            image.attributes.chromaticities.unwrap().red,
            settings.output_space.chromaticities().red
        );
        let channels = &image.layer_data.channel_data.list;
        assert_eq!(channels.len(), 13);
        for (k, axis) in ["axisX", "axisY", "axisZ"].iter().enumerate() {
            for (c, rgb) in ["R", "G", "B"].iter().enumerate() {
                let name = format!("{axis}.{rgb}");
                let channel = channels
                    .iter()
                    .find(|ch| ch.name.to_string() == name)
                    .unwrap();
                let exr::image::FlatSamples::F32(values) = &channel.sample_data else {
                    panic!("Expected float data")
                };
                assert_eq!(values.len(), axes.len());
                for (i, v) in values.iter().enumerate() {
                    assert_eq!(*v, axes[i][k][c]);
                }
            }
        }
    }

    #[test]
    fn indirect_coefficients_point_to_the_reflector_instead_of_the_lamp() {
        let mut ceiling = plane(8, 1.);
        ceiling.indices.reverse();
        for p in &mut ceiling.positions {
            p[0] = p[0] * 5. + 0.5;
            p[1] = p[1] * 10. - 4.5;
        }
        let mut renderer = Renderer::new(
            Scene {
                meshes: vec![plane(7, 0.), ceiling],
                materials: vec![Material::default()],
                ..Default::default()
            },
            Lights {
                environment: [0.; 3],
                sources: vec![Light::Directional {
                    direction: [0., 0., -1.],
                    color: [1., 0., 0.],
                    intensity: PI,
                    shadows: false,
                }],
            },
        )
        .unwrap();
        let mut job = BakeSettings {
            object: 7,
            width: 1,
            height: 1,
            padding: 0,
            directional: true,
            samples: 1,
            bounces: 0,
            ..Default::default()
        };
        let dark = renderer.bake(&job, |_, _| true).unwrap().unwrap();
        assert_eq!(dark.pixels(), &[[0.; 3]]);
        job.samples = 8192;
        job.bounces = 1;
        let map = renderer.bake(&job, |_, _| true).unwrap().unwrap();
        let [x, y, z] = map.directions().unwrap()[0].map(Vec3::from);
        assert!(x.x > 0.15 && y.x.abs() < 0.03 && z.x > 0.3, "{x} {y} {z}");
        assert!(z.abs_diff_eq(Vec3::from(map.pixels()[0]), 1e-5));
    }

    #[test]
    fn uniform_sky_has_no_preferred_tangent_and_a_blocker_removes_the_lamps() {
        let mut settings = BakeSettings {
            object: 7,
            width: 1,
            height: 1,
            padding: 0,
            directional: true,
            samples: 32768,
            bounces: 1,
            ..Default::default()
        };
        let map = fixture(false, 1.)
            .bake(&settings, |_, _| true)
            .unwrap()
            .unwrap();
        let [x, y, z] = map.directions().unwrap()[0].map(Vec3::from);
        assert!(x.abs_diff_eq(Vec3::X * 0.6, 0.02), "{x}");
        assert!(y.abs_diff_eq(-Vec3::Y * 0.8, 0.02), "{y}");
        assert!(z.abs_diff_eq(Vec3::new(1.8, 1.6, 1.), 0.02), "{z}");
        assert!(z.abs_diff_eq(Vec3::from(map.pixels()[0]), 1e-5));
        settings.samples = 4;
        settings.bounces = 0;
        let shaded = fixture(true, 0.)
            .bake(&settings, |_, _| true)
            .unwrap()
            .unwrap();
        assert_eq!(shaded.directions().unwrap()[0], [[0.; 3]; 3]);
    }
}
