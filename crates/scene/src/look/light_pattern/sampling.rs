//! Sample the same projection, water field and slide that the viewport uses.
//! Keep a single shared field for each sharpness in a render.
use super::*;
use pentimento_renderer as render;
use std::f32::consts::TAU;

#[derive(Default)]
pub(crate) struct Fields(Vec<(u8, Arc<Vec<f32>>)>);

enum Image {
    Water(Arc<Vec<f32>>),
    Picture(Arc<Slide>),
}

pub(crate) struct Projection {
    rows: Mat4,
    image: Image,
    repeat: bool,
    strength: f32,
    first: Vec2,
    second: Vec2,
    sway: f32,
}

impl Fields {
    pub(crate) fn project(
        &mut self,
        light: &SceneLight,
        place: &Transform,
        seconds: f32,
    ) -> Option<Projection> {
        let pattern = light.settings.pattern.as_ref()?;
        let (image, aspect) = match Source::of(light)? {
            Source::Net(step) => {
                let net = if let Some((_, net)) = self.0.iter().find(|(s, _)| *s == step) {
                    net.clone()
                } else {
                    let net = Arc::new(caustics::net(f32::from(step) / STEPS));
                    self.0.push((step, net.clone()));
                    net
                };
                (Image::Water(net), 1.)
            }
            Source::Slide(slide) => {
                let aspect = slide.width as f32 / slide.height as f32;
                (Image::Picture(slide), aspect)
            }
        };
        let elapsed = seconds * pattern.drift;
        Some(Projection {
            rows: rows(&light.settings, pattern, place.compute_affine(), aspect),
            image,
            repeat: pattern.repeat,
            strength: pattern.strength,
            first: PACE * elapsed,
            second: OTHER_PACE * elapsed,
            sway: SWAYS * elapsed,
        })
    }
}

fn sample(
    uv: Vec2,
    width: usize,
    height: usize,
    repeat: bool,
    read: impl Fn(usize) -> Vec3,
) -> Vec3 {
    let p = uv * Vec2::new(width as f32, height as f32) - Vec2::splat(0.5);
    let t = p - p.floor();
    let coord = |a: i64, n: usize| {
        if repeat {
            a.rem_euclid(n as i64) as usize
        } else {
            a.clamp(0, n as i64 - 1) as usize
        }
    };
    let [x, y] = p.floor().as_i64vec2().to_array();
    let row = |j| {
        let base = coord(j, height) * width;
        read(base + coord(x, width)).lerp(read(base + coord(x.saturating_add(1), width)), t.x)
    };
    row(y).lerp(row(y.saturating_add(1)), t.y)
}

impl Projection {
    pub(crate) fn table(&self) -> render::table::Projection {
        use render::table::{Picture, Pixels, Slide as Shown};
        let slide = match &self.image {
            Image::Water(net) => Shown::Water {
                net: Picture {
                    width: caustics::EDGE as u32,
                    height: caustics::EDGE as u32,
                    pixels: Pixels::Gray(net.clone()),
                    repeats: true,
                },
                first: self.first,
                second: self.second,
                sway: self.sway,
            },
            Image::Picture(slide) => Shown::Picture {
                picture: Picture {
                    width: slide.width,
                    height: slide.height,
                    pixels: Pixels::Linear(slide.linear_pixels().collect()),
                    repeats: self.repeat,
                },
                moved: self.first,
            },
        };
        let rows = self.rows;
        render::table::Projection {
            rows: [rows.x_axis, rows.y_axis, rows.z_axis],
            slide,
            strength: self.strength,
        }
    }

    pub(crate) fn at(&self, position: Vec3) -> Vec3 {
        let whole = position.extend(1.);
        let depth = self.rows.z_axis.dot(whole);
        if depth <= 0. {
            return Vec3::ONE;
        }
        let uv = Vec2::new(self.rows.x_axis.dot(whole), self.rows.y_axis.dot(whole)) / depth + 0.5;
        let color = match &self.image {
            Image::Picture(slide) => {
                if !self.repeat && (uv.min_element() < 0. || uv.max_element() > 1.) {
                    Vec3::ZERO
                } else {
                    let at = if self.repeat { uv + self.first } else { uv };
                    sample(
                        at,
                        slide.width as usize,
                        slide.height as usize,
                        self.repeat,
                        |i| slide.pixel(i),
                    )
                }
            }
            Image::Water(net) => {
                let read = |p| {
                    sample(p, caustics::EDGE, caustics::EDGE, true, |i| {
                        Vec3::splat(net[i])
                    })
                };
                // Keep in step with light_pattern_net in shaders/pattern.wesl.
                let bent = uv
                    + 0.016
                        * Vec2::new(
                            (TAU * (uv.dot(Vec2::new(0.9, 1.7)) + self.sway)).sin(),
                            (TAU * (uv.dot(Vec2::new(1.6, -1.1)) - 2. * self.sway + 0.3)).sin(),
                        );
                let turned = 1.17
                    * Vec2::new(
                        bent.dot(Vec2::new(0.7986, -0.6018)),
                        bent.dot(Vec2::new(0.6018, 0.7986)),
                    );
                let layer = (TAU * uv.dot(Vec2::new(0.31, 0.17))).sin()
                    * (TAU * uv.dot(Vec2::new(-0.13, 0.37)) + 1.).sin();
                let t = ((layer + 0.12) / 0.24).clamp(0., 1.);
                read(bent + self.first).lerp(read(turned + self.second), t * t * (3. - 2. * t))
            }
        };
        Vec3::ONE.lerp(color, self.strength)
    }
}
