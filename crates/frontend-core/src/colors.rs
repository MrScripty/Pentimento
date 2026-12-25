//! Colors as people choose them: hue, saturation and brightness, and hex.
//!
//! Hex and the choice by hue use sRGB. Painting and material graphs use linear
//! light; lights and the look of the scene take sRGB.

/// Hue in degrees, saturation and brightness from 0 to 1.
pub type Hsv = [f32; 3];
pub type Rgb = [f32; 3];

pub fn to_srgb(linear: Rgb) -> Rgb {
    linear.map(|v| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    })
}
pub fn to_linear(srgb: Rgb) -> Rgb {
    srgb.map(|v| {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

pub fn to_bytes(srgb: Rgb) -> [u8; 3] {
    srgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}
pub fn to_hex(srgb: Rgb) -> String {
    let [r, g, b] = to_bytes(srgb);
    format!("#{r:02x}{g:02x}{b:02x}")
}
/// Reads `#rgb`, `rrggbb` and the like; none when it is not a color.
pub fn parse_hex(text: &str) -> Option<Rgb> {
    let digits = text.trim();
    let digits = digits.strip_prefix('#').unwrap_or(digits);
    let values: Option<Vec<u32>> = digits.chars().map(|c| c.to_digit(16)).collect();
    let bytes = match values?[..] {
        [r, g, b] => [r * 17, g * 17, b * 17],
        [a, b, c, d, e, f] => [a * 16 + b, c * 16 + d, e * 16 + f],
        _ => return None,
    };
    Some(bytes.map(|v| v as f32 / 255.0))
}

pub fn to_hsv([r, g, b]: Rgb) -> Hsv {
    let high = r.max(g).max(b);
    let range = high - r.min(g).min(b);
    if range <= 0.0 {
        return [0.0, 0.0, high];
    }
    let sector = if high == r {
        (g - b) / range
    } else if high == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    [(sector * 60.0 + 360.0) % 360.0, range / high, high]
}
pub fn from_hsv([hue, saturation, value]: Hsv) -> Rgb {
    [5.0, 3.0, 1.0].map(|offset: f32| {
        let k = (offset + hue / 60.0) % 6.0;
        value - value * saturation * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}
/// The hue and saturation of `color`, with those of `before` where it has none:
/// black, white and grey must not forget what was chosen.
pub fn hsv_after(before: Hsv, color: Rgb) -> Hsv {
    let next = to_hsv(color);
    let grey = next[1] == 0.0 || next[2] == 0.0;
    let hue = if grey { before[0] } else { next[0] };
    let saturation = if next[2] == 0.0 { before[1] } else { next[1] };
    [hue, saturation, next[2]]
}

/// Colors used lately, newest first, as hex.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecentColors(Vec<String>);
impl RecentColors {
    const KEPT: usize = 16;

    pub fn remember(&mut self, hex: &str) {
        if self.0.first().is_some_and(|c| c == hex) {
            return;
        }
        self.0.retain(|c| c != hex);
        self.0.insert(0, hex.into());
        self.0.truncate(Self::KEPT);
    }
    pub fn newest(&self) -> &[String] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_is_read_in_its_usual_spellings_only() {
        assert_eq!(parse_hex(" #ff8000 ").map(to_hex).unwrap(), "#ff8000");
        assert_eq!(parse_hex("f80").map(to_hex).unwrap(), "#ff8800");
        for wrong in ["", "#", "#12345", "+12345", "#zz0000", "\u{e9}0808"] {
            assert_eq!(parse_hex(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn colors_survive_the_way_through_hue_and_through_light() {
        for hex in ["#000000", "#ffffff", "#7caacb", "#ff0000", "#12ab34"] {
            let color = parse_hex(hex).unwrap();
            assert_eq!(to_hex(from_hsv(to_hsv(color))), hex);
            assert_eq!(to_hex(to_srgb(to_linear(color))), hex);
        }
        assert!((to_linear([0.5; 3])[0] - 0.214).abs() < 0.001);
    }

    #[test]
    fn grey_and_black_keep_the_hue_that_was_chosen() {
        let chosen = [210.0, 0.6, 0.9];
        assert_eq!(hsv_after(chosen, [0.5; 3]), [210.0, 0.0, 0.5]);
        assert_eq!(hsv_after(chosen, [0.0; 3]), [210.0, 0.6, 0.0]);
        assert_eq!(hsv_after(chosen, [1.0, 0.0, 0.0]), [0.0, 1.0, 1.0]);
    }

    #[test]
    fn lately_used_colors_are_kept_once_and_newest_first() {
        let mut recent = RecentColors::default();
        for i in 0..20 {
            recent.remember(&format!("#0000{i:02x}"));
        }
        recent.remember("#00000a");
        assert_eq!(recent.newest().len(), 16);
        assert_eq!(recent.newest()[0], "#00000a");
        assert_eq!(recent.newest()[1], "#000013");
    }
}
