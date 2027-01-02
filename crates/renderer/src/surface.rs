//! Material evaluation at a ray intersection. A camera ray, a reflected
//! ray and a shadow ray sample the same texture and vertex attributes.
use super::*;

impl Geometry {
    /// Interpolate smooth normals, falling back to the geometric face normal.
    pub(super) fn normal(&self, point: &painting::SurfacePoint, moment: f32) -> Option<Vec3> {
        let corners = self.surface.render_corners(point.face);
        let [a, b, c] = match self.later_normals.len() {
            // Strands have their direction in place of a normal, which turns otherwise.
            0 if self.surface.strands().is_some() => corners.map(|v| self.normals[v as usize]),
            0 => corners.map(|v| self.surface.turned(self.normals[v as usize])),
            steps => {
                let (step, part) = painting::step_of(moment, steps);
                let from = match step {
                    0 => &self.normals,
                    _ => &self.later_normals[step - 1],
                };
                let to = &self.later_normals[step];
                corners.map(|v| from[v as usize].lerp(to[v as usize], part))
            }
        };
        let w = point.barycentric;
        (w.x * a + w.y * b + w.z * c).try_normalize().or_else(|| {
            let [p, q, r] = self.surface.face_positions_at(point.face, moment);
            (q - p).cross(r - p).try_normalize()
        })
    }

    /// The direction of the first texture coordinate along the surface, and the one across.
    fn tangents(&self, face: u32, normal: Vec3, moment: f32) -> Option<(Vec3, Vec3)> {
        let [a, b, c] = self.surface.face_positions_at(face, moment);
        let [s, t, u] = self.surface.face_uvs(face)?;
        let (first, second) = (t - s, u - s);
        let determinant = first.perp_dot(second);
        if determinant.abs() <= 1e-12 {
            return None;
        }
        let tangent = ((b - a) * second.y - (c - a) * first.y) / determinant;
        let tangent = (tangent - normal * tangent.dot(normal)).try_normalize()?;
        let handedness = (b - a).cross(c - a).dot(normal).signum() * determinant.signum();
        Some((tangent, normal.cross(tangent) * handedness))
    }

    pub(super) fn mapped_normal(
        &self,
        face: u32,
        normal: Vec3,
        mut tangent_normal: Vec3,
        flip_y: bool,
        moment: f32,
    ) -> Option<Vec3> {
        let (tangent, other) = self.tangents(face, normal, moment)?;
        if flip_y {
            tangent_normal.y = -tangent_normal.y;
        }
        (tangent * tangent_normal.x + other * tangent_normal.y + normal * tangent_normal.z)
            .try_normalize()
    }

    /// Where a highlight is stretched to.
    pub(super) fn grain(&self, face: u32, normal: Vec3, turn: f32, moment: f32) -> Vec3 {
        let (along, across) = self.tangents(face, normal, moment).unwrap_or_else(|| {
            let along = Vec3::Y
                .cross(normal)
                .try_normalize()
                .unwrap_or_else(|| normal.any_orthonormal_vector());
            (along, normal.cross(along))
        });
        along * turn.cos() + across * turn.sin()
    }
}

impl Studio {
    pub(super) fn hit(&self, origin: Vec3, dir: Vec3, distance: f32, moment: f32) -> Option<Hit> {
        let (object, point) = self.nearest(origin, dir, distance, moment)?;
        self.shade(&self.objects[object as usize], point, dir, moment)
    }

    /// The number of the object that a ray meets first, and where.
    pub(super) fn nearest(
        &self,
        origin: Vec3,
        dir: Vec3,
        distance: f32,
        moment: f32,
    ) -> Option<(u32, painting::SurfacePoint)> {
        self.index.nearest(origin, dir, distance, |i, limit| {
            let obj = &self.objects[i as usize];
            #[cfg(not(target_arch = "wasm32"))]
            if obj.volume_only() {
                return None;
            }
            let sides = painting::FaceSides::Both;
            let hit = (obj.surface).raycast_at(origin, dir, limit, sides, moment)?;
            Some((hit.t, (i, hit.point)))
        })
    }

    pub(super) fn shade(
        &self,
        object: &Geometry,
        point: painting::SurfacePoint,
        dir: Vec3,
        moment: f32,
    ) -> Option<Hit> {
        if let Some((strands, size)) = object.surface.strands() {
            let radius = size * strands.radius(&point);
            return self.strand(object, point, dir, (radius, moment));
        }
        let authored = object.normal(&point, moment)?;
        let mut hit = self.material(object, point, dir, (authored, moment))?;
        let corners = object.surface.face_positions_at(point.face, moment);
        hit.set_geometry(corners, point.barycentric, dir, object.surface.apart());
        if !object.surface.later().is_empty() && hit.emission != Vec3::ZERO {
            // Lights are chosen by their areas as the shutter opens.
            let area = |[a, b, c]: [Vec3; 3]| (b - a).cross(c - a).length();
            hit.light_cosine *= area(corners) / area(object.surface.face_positions(point.face));
        }
        if hit.dielectric_boundary() {
            // Winding can be mirrored. The unperturbed normal selects the
            // exterior hemisphere, then the face decides which side was hit.
            let entering = authored.dot(hit.offset_normal) >= 0.;
            if entering != hit.entering {
                hit.entering = entering;
                hit.normal = hit.offset_normal.normalize();
            }
        }
        Some(hit)
    }

    /// A strand of hair. What its material says holds for both of its sides.
    fn strand(
        &self,
        object: &Geometry,
        mut point: painting::SurfacePoint,
        dir: Vec3,
        (radius, moment): (f32, f32),
    ) -> Option<Hit> {
        let across = std::mem::take(&mut point.barycentric.z);
        let along = object.surface.carried(object.normal(&point, moment)?);
        let along = along.try_normalize()?;
        let normal = along.cross(along.cross(dir)).try_normalize();
        let normal = normal.unwrap_or_else(|| along.any_orthonormal_vector());
        let hit = self.material(object, point, dir, (normal, moment))?;
        let from = &self.materials[object.material].hair;
        let hair = bsdf::Hair {
            along,
            across,
            radius,
            roughness: [hit.roughness, from.around],
            tilt: from.tilt,
            ior: hit.ior,
            color: hit.color,
        };
        Some(Hit {
            hair: Some(hair),
            normal,
            entering: true,
            sheet: (0., Vec3::ZERO),
            below: None,
            opacity: 1.,
            glass: 0.,
            metallic: 0.,
            emission: Vec3::ZERO,
            unlit: false,
            ..hit
        })
    }

    fn material(
        &self,
        object: &Geometry,
        point: painting::SurfacePoint,
        dir: Vec3,
        (mut normal, moment): (Vec3, f32),
    ) -> Option<Hit> {
        let corners = object.surface.render_corners(point.face);
        let w = point.barycentric;
        let entering = normal.dot(dir) <= 0.;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(graph) = &object.materialx {
            let at = (&point, moment);
            let mut hit = graph.hit(object, at, normal, entering, self.working_space, -dir);
            if hit.normal.dot(dir) > 0. {
                hit.normal = if entering { normal } else { -normal };
            }
            hit.emission *= self.lights.unit();
            return Some(hit);
        }
        let from = &self.materials[object.material];
        let to_working = self.working_space.from_rec709();
        let uv = object
            .surface
            .uv(&point)
            .map(|p| from.uv_transform.transform_point2(p));
        let data = |image: Option<usize>| {
            image
                .zip(uv)
                .map(|(i, p)| self.textures[i].sample(p, false))
        };
        let convert = |v: Vec4, matrix: glam::Mat3| (matrix * v.truncate()).extend(v.w);
        let sample_color = |image: Option<usize>| {
            image.zip(uv).map_or(Vec4::ONE, |(i, p)| {
                let texture = &self.textures[i];
                let matrix = if texture.acescg.is_empty() {
                    to_working
                } else {
                    ColorSpace::AcesCg.transform_to(self.working_space)
                };
                convert(texture.sample(p, true), matrix)
            })
        };
        let [glass, coat, emission, sheen] = data(from.finish_texture).map_or(
            [from.transmission, from.finish_coat, from.glow, from.sheen],
            |v| v.to_array(),
        );
        let mut base = convert(Vec4::from_array(from.base_color), to_working);
        if !object.colors.is_empty() {
            let [a, b, c] = corners.map(|i| Vec4::from(object.colors[i as usize]));
            base *= convert(a * w.x + b * w.y + c * w.z, to_working);
        }
        base *= sample_color(from.base_texture);
        // Only reflectance is bounded. Radiance can include signed HDR values.
        let color = if from.unlit {
            base.truncate()
        } else {
            base.truncate().clamp(Vec3::ZERO, Vec3::ONE)
        };
        let opacity = match from.alpha_mode {
            AlphaMode::Opaque => 1.,
            AlphaMode::Mask(threshold) => {
                if base.w >= threshold {
                    1.
                } else {
                    0.
                }
            }
            _ => base.w.clamp(0., 1.),
        };
        let surface = data(from.surface_texture).unwrap_or(Vec4::ONE);
        let emissive = sample_color(from.emission_texture).truncate();
        let occlusion = data(from.occlusion_texture).map_or(1., |v| v.x);
        let body = from.body.sample(data);
        let reflectance = body.reflections * data(from.reflectance_texture).map_or(1., |v| v.w);
        let authored = normal;
        if let Some(texel) = data(from.normal_texture)
            && let Some(mapped) = object.mapped_normal(
                point.face,
                normal,
                texel.truncate() * 2. - 1.,
                from.flip_normal_map_y,
                moment,
            )
            && (mapped.dot(dir) <= 0.) == entering
        {
            normal = mapped;
        }
        if !entering {
            normal = -normal;
        }
        let rough = (from.roughness * surface.y).clamp(0., 1.);
        let (stretch, roughness) = if from.anisotropy > 0. {
            let along = object.grain(point.face, authored, from.anisotropy_rotation, moment);
            let (stretch, roughness) = bsdf::Stretch::new(rough, from.anisotropy, along);
            (Some(stretch), roughness)
        } else {
            (None, rough)
        };
        let dielectric_f0 =
            (to_working * Vec3::from_array(from.dielectric_f0) * reflectance.powi(2))
                .clamp(Vec3::ZERO, Vec3::ONE);
        Some(Hit {
            diffuse_bsdf: None,
            object: object.index,
            sheet: (
                body.through,
                (to_working * Vec3::from(body.far_color)).clamp(Vec3::ZERO, Vec3::ONE),
            ),
            below: below::Below::new(body.scatter * (1. - glass), body.reach.into(), body.glow)
                .filter(|_| opacity >= 1.),
            offset_normal: Vec3::ZERO,
            light_cosine: 0.,
            moment,
            unlit: from.unlit,
            position: point.position,
            normal,
            entering,
            color,
            opacity,
            two_sided: from.double_sided,
            occlusion,
            ior: from.ior.max(1.),
            dielectric_f0,
            transmission_color: color,
            coat_roughness: if coat >= from.coat {
                0.12
            } else {
                from.coat_roughness
            },
            glass: glass.clamp(0., 1.),
            coat: coat.max(from.coat).clamp(0., 1.),
            sheen: sheen.clamp(0., 1.),
            share: Vec3::ONE,
            fuzz: None,
            clear: false,
            patchy: false,
            emission: if from.unlit {
                color * self.lights.unit()
            } else {
                let unit = self.lights.exposure_unit();
                let weight = from.emissive_exposure_weight;
                (to_working * Vec3::from_array(from.emission))
                    * emissive
                    * (unit * (1. - weight) + weight)
                    + base.truncate() * (4. * emission * unit)
            },
            metallic: (from.metallic * surface.z).clamp(0., 1.),
            roughness,
            stretch,
            hair: None,
            film: bsdf::Film::new(
                from.film_thickness,
                from.film_ior,
                dielectric_f0,
                color,
                to_working,
            ),
            dispersion: from.dispersion,
        })
    }

    /// Alpha coverage is sampled independently of the bounce budget. A cutout
    /// in a stack of leaves must still see the background at zero bounces.
    pub(super) fn visible(
        &self,
        origin: Vec3,
        dir: Vec3,
        moment: f32,
        random: &mut Random,
    ) -> Option<Hit> {
        let first = self.hit(origin, dir, f32::INFINITY, moment)?;
        self.coverage(origin, dir, random, first)
    }

    // Resolve additional cutout layers locally, as for transparent shadows.
    fn coverage(
        &self,
        mut origin: Vec3,
        dir: Vec3,
        random: &mut Random,
        mut hit: Hit,
    ) -> Option<Hit> {
        loop {
            if hit.opacity >= 1. || (hit.opacity > 0. && random.next() < hit.opacity) {
                return Some(hit);
            }
            let next = hit.position - hit.offset_normal;
            if (next - origin).dot(dir) <= 0. {
                return None;
            }
            origin = next;
            hit = self.hit(origin, dir, f32::INFINITY, hit.moment)?;
        }
    }

    /// Distance to a surface which separates nearby light probes, in cell widths.
    /// A value above one means that the whole interval is clear.
    pub(super) fn clearance(&self, start: Vec3, dir: Vec3, step: f32) -> f32 {
        let mut origin = start;
        let mut distance = step;
        while distance > 0. {
            let Some(hit) = self.hit(origin, dir, distance, 0.) else {
                break;
            };
            if (1. - hit.glass) * hit.opacity > 0.5 {
                return (hit.position - start).dot(dir) / step;
            }
            let next = hit.position - hit.offset_normal;
            let moved = (next - origin).dot(dir);
            if moved <= 0. {
                break;
            }
            distance -= moved;
            origin = next;
        }
        f32::INFINITY
    }

    /// Light that comes through glass, cutouts and fog.
    pub(super) fn transmission(
        &self,
        mut origin: Vec3,
        dir: Vec3,
        mut distance: f32,
        moment: f32,
    ) -> Vec3 {
        let mut blocker = self.hit(origin, dir, distance, moment);
        let mut amount = self.volume_pass(origin, dir, distance);
        while let Some(hit) = blocker {
            let filter = if hit.entering {
                hit.transmission_color
            } else {
                Vec3::ONE
            };
            let filter = filter * hit.share;
            amount *= Vec3::ONE.lerp(filter * hit.glass * (1. - hit.metallic), hit.opacity);
            if amount.max_element() < 1e-5 {
                return Vec3::ZERO;
            }
            let next = hit.position - hit.offset_normal;
            let moved = (next - origin).dot(dir);
            if moved <= 0. {
                break;
            }
            distance -= moved;
            origin = next;
            if distance <= 0. {
                break;
            }
            blocker = self.hit(origin, dir, distance, moment);
        }
        amount
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lit_reflectance_is_bounded_without_clipping_radiance() {
        struct Exposed;
        impl Lighting for Exposed {
            fn light_count(&self) -> usize {
                0
            }
            fn sample(&self, _: usize, _: Vec3, _: Vec2) -> Option<LightSample> {
                None
            }
            fn environment(&self, _: Vec3, _: bool, _: Vec2) -> Vec3 {
                Vec3::ZERO
            }
            fn through_medium(&self, _: Vec3, _: f32) -> (Vec3, Vec3) {
                (Vec3::ONE, Vec3::ZERO)
            }
            fn unit(&self) -> f32 {
                2.
            }
            fn exposure_unit(&self) -> f32 {
                0.25
            }
        }
        let base = Vec3::new(-0.25, 0.5, 4.);
        let emission = Vec3::new(4., -2., 1.);
        let scene = Scene {
            meshes: vec![Mesh {
                positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
                indices: vec![0, 1, 2],
                ..Default::default()
            }],
            materials: vec![Material {
                base_color: base.extend(1.).to_array(),
                emission: emission.to_array(),
                emissive_exposure_weight: 0.5,
                glow: 0.5,
                body: Body {
                    reflections: 0.25,
                    scatter: 0.5,
                    reach: [0.02; 3],
                    glow: 0.25,
                    through: 0.5,
                    far_color: [0., 0.75, 0.],
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut studio = Studio::new(scene, Exposed).unwrap();
        let sample = |studio: &Studio| {
            studio
                .hit(Vec3::new(0.25, 0.25, 1.), -Vec3::Z, 2., 0.)
                .unwrap()
        };
        let hit = sample(&studio);
        assert_eq!(hit.color, Vec3::new(0., 0.5, 1.));
        assert_eq!(hit.transmission_color, hit.color);
        assert_eq!(hit.emission, emission * 0.625 + base * 0.5);
        assert_eq!(hit.dielectric_f0, Vec3::splat(0.04 * 0.25 * 0.25));
        assert_eq!(hit.sheet, (0.5, Vec3::Y * 0.75));
        assert_eq!(hit.below, below::Below::new(0.5, Vec3::splat(0.02), 0.25));
        studio.materials[0].transmission = 1.;
        assert!(sample(&studio).below.is_none());
        studio.materials[0].transmission = 0.;
        studio.materials[0].alpha_mode = AlphaMode::Blend;
        studio.materials[0].base_color[3] = 0.5;
        assert!(sample(&studio).below.is_none());
        studio.materials[0].unlit = true;
        assert_eq!(sample(&studio).emission, base * 2.);
    }

    #[test]
    fn repeat_wraps_filter_footprint_and_decodes_before_interpolation() {
        let mut image = Texture {
            width: 2,
            height: 1,
            acescg: Vec::new(),
            rgba: vec![128, 0, 0, 255, 0, 255, 0, 0],
            srgb: true,
            repeats: true,
        };
        let seam = Vec4::new(0.2158605 * 0.5, 0.5, 0., 0.5);
        assert!(image.sample(Vec2::ZERO, true).abs_diff_eq(seam, 1e-6));
        assert!(image.sample(Vec2::splat(-2.), true).abs_diff_eq(seam, 1e-6));
        image.repeats = false;
        assert_eq!(image.sample(Vec2::ONE, true), Vec4::Y);
    }

    #[test]
    fn acescg_modulates_colors_in_working_space_and_preserves_data_channels() {
        let scene = Scene {
            meshes: vec![Mesh {
                positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
                uvs: vec![[0.; 2]; 3],
                indices: vec![0, 1, 2],
                ..Default::default()
            }],
            materials: vec![Material {
                base_color: [1., 0.5, 0., 1.],
                emission: [0., 3., 1.],
                dielectric_f0: [0., 0., 0.04],
                base_texture: Some(0),
                emission_texture: Some(0),
                surface_texture: Some(0),
                reflectance_texture: Some(0),
                ..Default::default()
            }],
            textures: vec![Texture {
                width: 1,
                height: 1,
                rgba: vec![0, 128, 0, 128],
                srgb: true,
                ..Default::default()
            }],
        };
        let studio = Studio::prepare(scene, Lights::default(), ColorSpace::AcesCg).unwrap();
        let hit = studio
            .hit(Vec3::new(0.25, 0.25, 1.), -Vec3::Z, 2., 0.)
            .unwrap();
        let to_working = ColorSpace::AcesCg.from_rec709();
        let raw = 128_f32 / 255.;
        let decoded = 0.2158605;
        assert!(hit.color.abs_diff_eq(
            (to_working * Vec3::new(1., 0.5, 0.)) * (to_working * (Vec3::Y * decoded)),
            1e-6
        ));
        assert!(hit.emission.abs_diff_eq(
            (to_working * Vec3::new(0., 3., 1.)) * (to_working * (Vec3::Y * decoded)),
            1e-6
        ));
        assert!(
            hit.dielectric_f0
                .abs_diff_eq(to_working * (Vec3::Z * (0.04 * raw.powi(2))), 1e-6)
        );
        assert_eq!(hit.roughness, 0.5 * raw);
    }

    #[test]
    fn mirrored_glass_keeps_its_entry_side_with_generated_normals() {
        for normals in [Vec::new(), vec![[0., 0., 1.]; 3]] {
            let scene = Scene {
                meshes: vec![Mesh {
                    positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
                    indices: vec![0, 1, 2],
                    transform: glam::Affine3A::from_scale(Vec3::new(-1., 1., 1.)),
                    normals,
                    ..Default::default()
                }],
                materials: vec![Material {
                    base_color: [0.5, 0.25, 1., 1.],
                    transmission: 1.,
                    ..Default::default()
                }],
                ..Default::default()
            };
            let studio = Studio::new(scene, Lights::default()).unwrap();
            let origin = Vec3::new(-0.25, 0.25, 1.);
            let hit = studio.hit(origin, -Vec3::Z, 2., 0.).unwrap();
            assert!(hit.entering);
            assert_eq!(
                studio.transmission(origin, -Vec3::Z, 2., 0.),
                Vec3::new(0.5, 0.25, 1.)
            );
        }
    }

    #[test]
    fn smooth_grazing_normals_do_not_swap_glass_entry_and_exit() {
        let scene = Scene {
            meshes: vec![Mesh {
                positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
                normals: vec![[0.8, 0., 0.6]; 3],
                indices: vec![0, 1, 2],
                ..Default::default()
            }],
            materials: vec![Material {
                transmission: 1.,
                ..Default::default()
            }],
            ..Default::default()
        };
        let studio = Studio::new(scene, Lights::default()).unwrap();
        for sign in [1., -1.] {
            let direction = sign * Vec3::new(0.8, 0., -0.6);
            let origin = Vec3::new(0.25, 0.25, 0.) - direction;
            let hit = studio.hit(origin, direction, 2., 0.).unwrap();
            assert_eq!(hit.entering, sign > 0.);
            assert!(hit.normal.abs_diff_eq(sign * Vec3::Z, 1e-6));
        }
    }
}
