//! Whole-layer colour work shared by canvases and object textures.
//!
//! Pixels are associated linear RGBA. Tone filters work on display-referred
//! values, so a middle setting changes middle greys as an artist expects.

use crate::blend::{LayerBlend, blend_inside, blend_over};
use crate::tip::noise;
use glam::Vec2;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PixelFilter {
    Invert,
    /// Both from -1 to 1.
    BrightnessContrast {
        brightness: f32,
        contrast: f32,
    },
    /// Hue in degrees; saturation and lightness from -1 to 1.
    HueSaturation {
        hue: f32,
        saturation: f32,
        lightness: f32,
    },
    /// Input black and white points from 0 to 1, and a midtone gamma.
    Levels {
        black: f32,
        white: f32,
        gamma: f32,
    },
    /// Radius in pixels.
    Blur {
        radius: f32,
    },
    Sharpen {
        amount: f32,
        radius: f32,
    },
    /// Random lightness, with a grain size in pixels.
    Noise {
        amount: f32,
        size: f32,
    },
    Posterize {
        steps: u32,
    },
}

impl PixelFilter {
    /// Check the editor's filter ranges before starting a batch.
    pub fn validate(self) -> Result<(), String> {
        let signed = |v: f32| (-1.0..=1.).contains(&v);
        let radius_ok = |v: f32| (0.0..=256.).contains(&v);
        let valid = match self {
            Self::Invert => true,
            Self::BrightnessContrast {
                brightness,
                contrast,
            } => signed(brightness) && signed(contrast),
            Self::HueSaturation {
                hue,
                saturation,
                lightness,
            } => (-360.0..=360.).contains(&hue) && signed(saturation) && signed(lightness),
            Self::Levels {
                black,
                white,
                gamma,
            } => {
                (0.0..=0.99).contains(&black)
                    && (black + 0.01..=1.).contains(&white)
                    && (0.1..=10.).contains(&gamma)
            }
            Self::Blur { radius } => radius_ok(radius),
            Self::Sharpen { amount, radius } => radius_ok(radius) && (0.0..=10.).contains(&amount),
            Self::Noise { amount, size } => {
                (0.0..=1.).contains(&amount) && (1.0..=512.).contains(&size)
            }
            Self::Posterize { steps } => (2..=64).contains(&steps),
        };
        if valid {
            Ok(())
        } else {
            Err("Filter parameters outside editor ranges".into())
        }
    }
}

/// Linear to display-referred sRGB and back.
pub fn encode(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}
pub fn decode(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Lay a colour over every pixel, scaled by each pixel's coverage. With
/// `inside`, only existing paint changes colour.
pub fn fill(
    pixels: &mut [[f32; 4]],
    coverage: Option<&[f32]>,
    blend: LayerBlend,
    inside: bool,
    color: impl Fn(usize) -> [f32; 4],
) {
    for (i, p) in pixels.iter_mut().enumerate() {
        let amount = coverage.map_or(1.0, |c| c[i]);
        if amount <= 0.0 {
            continue;
        }
        let c = color(i);
        let alpha = c[3] * amount;
        let src = [c[0] * alpha, c[1] * alpha, c[2] * alpha, alpha];
        *p = if inside {
            blend_inside(src, *p, blend)
        } else {
            blend_over(src, *p, blend)
        };
    }
}

/// Apply a filter to the pixels where `within` is positive, or to all of them.
pub fn apply(
    pixels: &mut [[f32; 4]],
    width: u32,
    height: u32,
    filter: PixelFilter,
    within: Option<&[f32]>,
) {
    let tone = |pixels: &mut [[f32; 4]], change: &dyn Fn([f32; 3], usize) -> [f32; 3]| {
        for (i, p) in pixels.iter_mut().enumerate() {
            if p[3] <= 0.0 || within.is_some_and(|w| w[i] <= 0.0) {
                continue;
            }
            let shown = [0, 1, 2].map(|c| encode((p[c] / p[3]).clamp(0.0, 1.0)));
            let out = change(shown, i).map(|v| decode(v.clamp(0.0, 1.0)) * p[3]);
            *p = [out[0], out[1], out[2], p[3]];
        }
    };
    match filter {
        PixelFilter::Invert => tone(pixels, &|c, _| c.map(|v| 1.0 - v)),
        PixelFilter::BrightnessContrast {
            brightness,
            contrast,
        } => {
            // Contrast 1 is a hard threshold; -1 is flat grey.
            let slope = ((contrast.clamp(-1.0, 0.99) + 1.0) * std::f32::consts::FRAC_PI_4).tan();
            tone(pixels, &|c, _| {
                c.map(|v| (v - 0.5) * slope + 0.5 + brightness)
            });
        }
        PixelFilter::HueSaturation {
            hue,
            saturation,
            lightness,
        } => tone(pixels, &|c, _| {
            let (h, s, v) = to_hsv(c);
            let s = if saturation < 0.0 {
                s * (1.0 + saturation)
            } else {
                s + (1.0 - s) * saturation * s.min(1.0)
            };
            let c = from_hsv((h + hue / 360.0).rem_euclid(1.0), s.clamp(0.0, 1.0), v);
            if lightness < 0.0 {
                c.map(|v| v * (1.0 + lightness))
            } else {
                c.map(|v| v + (1.0 - v) * lightness)
            }
        }),
        PixelFilter::Levels {
            black,
            white,
            gamma,
        } => {
            let range = (white - black).max(1.0e-3);
            let power = gamma.clamp(0.05, 20.0).recip();
            tone(pixels, &|c, _| {
                c.map(|v| ((v - black) / range).clamp(0.0, 1.0).powf(power))
            });
        }
        PixelFilter::Posterize { steps } => {
            let last = steps.clamp(2, 256) as f32 - 1.0;
            tone(pixels, &|c, _| c.map(|v| (v * last).round() / last));
        }
        PixelFilter::Noise { amount, size } => {
            let size = size.max(1.0);
            tone(pixels, &|c, i| {
                let at = Vec2::new((i as u32 % width) as f32, (i as u32 / width) as f32) / size;
                // Off the lattice, or single-pixel grain would repeat its corners.
                let n = (noise(at + 0.37) - 0.5) * 2.0 * amount;
                c.map(|v| v + n)
            });
        }
        PixelFilter::Blur { radius } => blur(pixels, width, height, radius, within),
        PixelFilter::Sharpen { amount, radius } => {
            let mut soft = pixels.to_vec();
            blur(&mut soft, width, height, radius, within);
            for (p, s) in pixels.iter_mut().zip(soft) {
                if p[3] > 0.0 {
                    for c in 0..3 {
                        p[c] = (p[c] + (p[c] - s[c]) * amount).clamp(0.0, p[3]);
                    }
                }
            }
        }
    }
}

/// Gaussian-like blur from three box passes. Pixels outside `within` are neither
/// read nor changed.
fn blur(pixels: &mut [[f32; 4]], width: u32, height: u32, radius: f32, within: Option<&[f32]>) {
    let (w, h) = (width as usize, height as usize);
    let reach = (radius.clamp(0.0, 256.0) / 1.7).round() as usize;
    if reach == 0 || pixels.len() != w * h {
        return;
    }
    let inside = |i: usize| within.is_none_or(|m| m[i] > 0.0);
    for pass in 0..6 {
        let source = pixels.to_vec();
        let horizontal = pass % 2 == 0;
        let line = |out: &mut [[f32; 4]], first: usize| {
            // `out` holds whole rows, starting with row `first`.
            for (row, out) in out.chunks_exact_mut(w).enumerate() {
                let y = first + row;
                if horizontal {
                    let cell = |x: usize| y * w + x;
                    slide(
                        w,
                        reach,
                        |x| (source[cell(x)], inside(cell(x))),
                        |x, v| {
                            if inside(cell(x)) {
                                out[x] = v;
                            }
                        },
                    );
                } else {
                    // Whole rows are summed at a time, which reads memory in order.
                    let (from, to) = (y.saturating_sub(reach), (y + reach).min(h - 1));
                    let mut sum = vec![([0.0f32; 4], 0.0f32); w];
                    for r in from..=to {
                        for (x, (s, n)) in sum.iter_mut().enumerate() {
                            if inside(r * w + x) {
                                *n += 1.0;
                                for c in 0..4 {
                                    s[c] += source[r * w + x][c];
                                }
                            }
                        }
                    }
                    for (x, (s, n)) in sum.into_iter().enumerate() {
                        if n > 0.0 && inside(y * w + x) {
                            out[x] = s.map(|v| v / n);
                        }
                    }
                }
            }
        };
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(8);
        if cfg!(target_arch = "wasm32") || threads == 1 {
            line(pixels, 0);
            continue;
        }
        let rows = h.div_ceil(threads);
        let line = &line;
        std::thread::scope(|scope| {
            for (i, part) in pixels.chunks_mut(rows * w).enumerate() {
                scope.spawn(move || line(part, i * rows));
            }
        });
    }
}

fn slide(
    n: usize,
    reach: usize,
    read: impl Fn(usize) -> ([f32; 4], bool),
    mut write: impl FnMut(usize, [f32; 4]),
) {
    let (mut sum, mut count) = ([0.0f64; 4], 0.0f64);
    let mut add = |i: usize, sign: f64| {
        let (p, inside) = read(i);
        if inside {
            count += sign;
            for c in 0..4 {
                sum[c] += p[c] as f64 * sign;
            }
        }
        (sum, count)
    };
    for i in 0..reach.min(n) {
        add(i, 1.0);
    }
    for i in 0..n {
        let mut now = ([0.0; 4], 0.0);
        if i + reach < n {
            now = add(i + reach, 1.0);
        }
        if i > reach {
            now = add(i - reach - 1, -1.0);
        }
        if i + reach >= n && i <= reach {
            now = add(i, 0.0);
        }
        if now.1 > 0.0 {
            write(i, now.0.map(|v| (v / now.1) as f32));
        }
    }
}

/// Bring edited pixels back to valid associated colours. With `alpha`, every
/// pixel also gets back the opacity it had there.
pub fn keep_valid(pixels: &mut [[f32; 4]], alpha: Option<&[[f32; 4]]>) {
    for (i, p) in pixels.iter_mut().enumerate() {
        if let Some(before) = alpha {
            let a = before[i][3];
            let scale = if p[3] > 0.0 { a / p[3] } else { 0.0 };
            *p = [p[0] * scale, p[1] * scale, p[2] * scale, a];
        }
        let a = if p[3].is_finite() {
            p[3].clamp(0.0, 1.0)
        } else {
            0.0
        };
        for c in 0..3 {
            p[c] = if p[c].is_finite() {
                p[c].clamp(0.0, a)
            } else {
                0.0
            };
        }
        p[3] = a;
    }
}

/// How alike two pixels look, from 0 to 1, allowing `tolerance` of difference.
pub fn likeness(a: [f32; 4], b: [f32; 4], tolerance: f32) -> f32 {
    let shown = |p: [f32; 4]| {
        // Compare as displayed; hidden colour under transparency is ignored.
        [encode(p[0]), encode(p[1]), encode(p[2]), p[3]]
    };
    let (a, b) = (shown(a), shown(b));
    let difference = (0..4).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max);
    if difference <= tolerance.max(0.002) {
        1.0
    } else {
        0.0
    }
}

pub(crate) fn to_hsv(c: [f32; 3]) -> (f32, f32, f32) {
    let v = c[0].max(c[1]).max(c[2]);
    let range = v - c[0].min(c[1]).min(c[2]);
    if range <= 0.0 {
        return (0.0, 0.0, v);
    }
    let h = if v == c[0] {
        (c[1] - c[2]) / range
    } else if v == c[1] {
        2.0 + (c[2] - c[0]) / range
    } else {
        4.0 + (c[0] - c[1]) / range
    };
    ((h / 6.0).rem_euclid(1.0), range / v, v)
}
pub(crate) fn from_hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    [5.0f32, 3.0, 1.0].map(|n| {
        let k = (n + h * 6.0) % 6.0;
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(v: f32) -> [f32; 4] {
        let v = decode(v);
        [v, v, v, 1.0]
    }
    fn one(p: [f32; 4], filter: PixelFilter) -> [f32; 4] {
        let mut pixels = [p];
        apply(&mut pixels, 1, 1, filter, None);
        pixels[0].map(encode)
    }

    #[test]
    fn tone_filters_match_their_definitions_on_displayed_values() {
        let near = |a: f32, b: f32| assert!((a - b).abs() < 2e-3, "{a} {b}");
        near(one(gray(0.3), PixelFilter::Invert)[0], 0.7);
        let lifted = PixelFilter::BrightnessContrast {
            brightness: 0.2,
            contrast: 0.0,
        };
        near(one(gray(0.3), lifted)[0], 0.5);
        let levels = PixelFilter::Levels {
            black: 0.2,
            white: 0.8,
            gamma: 1.0,
        };
        near(one(gray(0.5), levels)[0], 0.5);
        near(one(gray(0.2), levels)[0], 0.0);
        near(one(gray(0.8), levels)[0], 1.0);
        near(one(gray(0.45), PixelFilter::Posterize { steps: 2 })[0], 0.0);
        let turned = PixelFilter::HueSaturation {
            hue: 120.0,
            saturation: 0.0,
            lightness: 0.0,
        };
        let green = one([1.0, 0.0, 0.0, 1.0], turned);
        near(green[0], 0.0);
        near(green[1], 1.0);
        let flat = PixelFilter::HueSaturation {
            hue: 0.0,
            saturation: -1.0,
            lightness: 0.0,
        };
        let out = one([0.7, 0.1, 0.2, 1.0], flat);
        near(out[0], out[1]);
        near(out[1], out[2]);
    }

    #[test]
    fn blur_keeps_the_total_and_ignores_what_lies_outside() {
        let (w, h) = (40u32, 30u32);
        let mut pixels = vec![[0.0; 4]; (w * h) as usize];
        pixels[(15 * w + 20) as usize] = [0.8, 0.4, 0.0, 1.0];
        apply(&mut pixels, w, h, PixelFilter::Blur { radius: 4.0 }, None);
        let total: f32 = pixels.iter().map(|p| p[3]).sum();
        assert!((total - 1.0).abs() < 0.01, "{total}");
        assert!(pixels[(15 * w + 22) as usize][3] > 0.001);

        let mut pixels: Vec<_> = (0..w * h)
            .map(|i| {
                if i % w < 20 {
                    [1.0, 0.0, 0.0, 1.0]
                } else {
                    [0.0, 0.0, 1.0, 1.0]
                }
            })
            .collect();
        let left: Vec<f32> = (0..w * h)
            .map(|i| if i % w < 20 { 1.0 } else { 0.0 })
            .collect();
        let before = pixels.clone();
        apply(
            &mut pixels,
            w,
            h,
            PixelFilter::Blur { radius: 6.0 },
            Some(&left),
        );
        for (a, b) in pixels.iter().zip(&before) {
            for c in 0..4 {
                assert!((a[c] - b[c]).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn every_filter_leaves_valid_pixels() {
        let (w, h) = (16u32, 16u32);
        let source: Vec<[f32; 4]> = (0..w * h)
            .map(|i| {
                let a = (i % 5) as f32 / 4.0;
                [a * (i % 7) as f32 / 6.0, a * (i % 3) as f32 / 2.0, a, a]
            })
            .collect();
        for filter in [
            PixelFilter::Invert,
            PixelFilter::BrightnessContrast {
                brightness: 0.9,
                contrast: 1.0,
            },
            PixelFilter::HueSaturation {
                hue: -200.0,
                saturation: 1.0,
                lightness: 0.5,
            },
            PixelFilter::Levels {
                black: 0.9,
                white: 0.1,
                gamma: 0.0,
            },
            PixelFilter::Blur { radius: 40.0 },
            PixelFilter::Sharpen {
                amount: 5.0,
                radius: 3.0,
            },
            PixelFilter::Noise {
                amount: 1.0,
                size: 0.0,
            },
            PixelFilter::Posterize { steps: 0 },
        ] {
            let mut pixels = source.clone();
            apply(&mut pixels, w, h, filter, None);
            keep_valid(&mut pixels, Some(&source));
            assert!(
                crate::uv_layers::valid_uv_pixels(&pixels, source.len()),
                "{filter:?}"
            );
            assert!(pixels.iter().zip(&source).all(|(a, b)| a[3] == b[3]));
        }
    }
}
