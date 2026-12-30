//! Material evaluation at a ray intersection. A camera ray, a reflected
//! ray and a shadow ray sample the same texture and vertex attributes.
use super::*;

impl Geometry {
    /// The smooth normal, or that of the face where there is none.
    pub(super) fn normal(&self, point: &painting::SurfacePoint) -> Option<Vec3> {
        let corners = self.surface.render_corners(point.face);
        let [a, b, c] = corners.map(|v| self.normals[v as usize]);
        let w = point.barycentric;
        (w.x * a + w.y * b + w.z * c).try_normalize().or_else(|| {
            let [p, q, r] = self.surface.face_positions(point.face);
            (q - p).cross(r - p).try_normalize()
        })
    }

    fn mapped_normal(
        &self,
        face: u32,
        normal: Vec3,
        mut tangent_normal: Vec3,
        flip_y: bool,
    ) -> Option<Vec3> {
        let [a, b, c] = self.surface.face_positions(face);
        let [s, t, u] = self.surface.face_uvs(face)?;
        let (first, second) = (t - s, u - s);
        let determinant = first.perp_dot(second);
        if determinant.abs() <= 1e-12 {
            return None;
        }
        let tangent = ((b - a) * second.y - (c - a) * first.y) / determinant;
        let tangent = (tangent - normal * tangent.dot(normal)).try_normalize()?;
        let handedness = (b - a).cross(c - a).dot(normal).signum() * determinant.signum();
        let other = normal.cross(tangent) * handedness;
        if flip_y {
            tangent_normal.y = -tangent_normal.y;
        }
        (tangent * tangent_normal.x + other * tangent_normal.y + normal * tangent_normal.z)
            .try_normalize()
    }
}

impl Studio {
    fn hit(&self, origin: Vec3, dir: Vec3, distance: f32) -> Option<Hit> {
        let (index, point) = self.index.nearest(origin, dir, distance, |i, limit| {
            let obj = &self.objects[i as usize];
            let hit = obj
                .surface
                .raycast(origin, dir, limit, painting::FaceSides::Both)?;
            Some((hit.t, (i, hit.point)))
        })?;
        let object = &self.objects[index as usize];
        let corners = object.surface.render_corners(point.face);
        let w = point.barycentric;
        let mut normal = object.normal(&point)?;
        let entering = normal.dot(dir) <= 0.;
        let look = &self.looks[object.material];
        let from = &look.from;
        let uv = object
            .surface
            .uv(&point)
            .map(|p| from.uv_transform.transform_point2(p));
        let [glass, coat, emission, sheen] = look.finish.at(uv);
        let body = look.finish.body.at(uv);
        let sample = |image: Option<usize>| image.zip(uv).map(|(i, p)| self.pictures[i].sample(p));
        let mut base = Vec4::from_array(from.base_color.to_linear().to_f32_array());
        if !object.colors.is_empty() {
            let [a, b, c] = corners.map(|i| Vec4::from(object.colors[i as usize]));
            base *= a * w.x + b * w.y + c * w.z;
        }
        base *= sample(look.color).unwrap_or(Vec4::ONE);
        let color = base.truncate().max(Vec3::ZERO);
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
        let surface = sample(look.surface).unwrap_or(Vec4::ONE);
        let emissive = sample(look.emissive).unwrap_or(Vec4::ONE).truncate();
        let occlusion = sample(look.occlusion).map_or(1., |v| v.x);
        if let Some(texel) = sample(look.normal)
            && let Some(mapped) = object.mapped_normal(
                point.face,
                normal,
                texel.truncate() * 2. - 1.,
                from.flip_normal_map_y,
            )
            && (mapped.dot(dir) <= 0.) == entering
        {
            normal = mapped;
        }
        if !entering {
            normal = -normal;
        }
        Some(Hit {
            position: point.position,
            normal,
            object: index,
            entering,
            color,
            opacity,
            two_sided: from.double_sided,
            occlusion,
            ior: from.ior.max(1.),
            glass: glass.clamp(0., 1.),
            coat: coat.max(from.clearcoat),
            // The viewport gives the polished layer of a graph this highlight.
            coat_roughness: if coat >= from.clearcoat {
                0.12
            } else {
                from.clearcoat_perceptual_roughness
            },
            sheen,
            reflectance: 0.16 * body.reflections.powi(2),
            sheet: (body.through, body.far_color),
            below: below::Below::new(body.scatter * (1. - glass), body.reach, body.glow)
                .filter(|_| opacity >= 1.),
            // As in the viewport, a glow looks alike whatever the exposure is, apart from the
            // part of the material's own that its weight gives to the camera.
            emission: Vec3::from_array(from.emissive.to_f32_array_no_alpha())
                * emissive
                * (self.unit + (1. - self.unit) * from.emissive_exposure_weight)
                + color * (4. * emission * self.unit),
            metallic: (from.metallic * surface.z).clamp(0., 1.),
            roughness: (from.perceptual_roughness * surface.y).clamp(0., 1.),
        })
    }

    /// Alpha coverage is sampled independently of the bounce budget. A cutout
    /// in a stack of leaves must still see the background at zero bounces.
    pub(super) fn visible(&self, mut origin: Vec3, dir: Vec3, random: &mut Random) -> Option<Hit> {
        loop {
            let hit = self.hit(origin, dir, f32::INFINITY)?;
            if hit.opacity >= 1. || (hit.opacity > 0. && random.next() < hit.opacity) {
                return Some(hit);
            }
            let next = advance(hit.position, dir);
            if (next - origin).dot(dir) <= 0. {
                return None;
            }
            origin = next;
        }
    }

    /// Distance to a surface which separates nearby light probes, in cell widths.
    /// A value above one means that the whole interval is clear.
    pub(super) fn clearance(&self, start: Vec3, dir: Vec3, step: f32) -> f32 {
        let mut origin = start;
        let mut distance = step;
        while distance > 0. {
            let Some(hit) = self.hit(origin, dir, distance) else {
                break;
            };
            if (1. - hit.glass) * hit.opacity > 0.5 {
                return (hit.position - start).dot(dir) / step;
            }
            let next = advance(hit.position, dir);
            let moved = (next - origin).dot(dir);
            if moved <= 0. {
                break;
            }
            distance -= moved;
            origin = next;
        }
        f32::INFINITY
    }

    pub(super) fn transmission(&self, mut origin: Vec3, dir: Vec3, mut distance: f32) -> Vec3 {
        let mut amount = Vec3::ONE;
        while distance > 0. {
            let Some(hit) = self.hit(origin, dir, distance) else {
                break;
            };
            let filter = if hit.entering { hit.color } else { Vec3::ONE };
            amount *= Vec3::ONE.lerp(filter * hit.glass, hit.opacity);
            if amount.max_element() < 1e-5 {
                return Vec3::ZERO;
            }
            let next = advance(hit.position, dir);
            let moved = (next - origin).dot(dir);
            if moved <= 0. {
                break;
            }
            distance -= moved;
            origin = next;
        }
        amount
    }
}

fn advance(position: Vec3, dir: Vec3) -> Vec3 {
    position + dir * (1e-5 * position.abs().max_element().max(1.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_wraps_filter_footprint_and_decodes_before_interpolation() {
        let mut image = Picture {
            width: 2,
            height: 1,
            rgba: vec![128, 0, 0, 255, 0, 255, 0, 0],
            srgb: true,
            repeats: true,
        };
        let seam = Vec4::new(Srgba::gamma_function(128. / 255.) * 0.5, 0.5, 0., 0.5);
        assert!(image.sample(Vec2::ZERO).abs_diff_eq(seam, 1e-6));
        assert!(image.sample(Vec2::splat(-2.)).abs_diff_eq(seam, 1e-6));
        image.repeats = false;
        assert_eq!(image.sample(Vec2::ONE), Vec4::Y);
    }
}
