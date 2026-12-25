//! Work on a whole layer: every adjustment with its numbers and where they start.
use crate::numbers::Range;
use pentimento_ipc::{PaintFilter, PaintHeightEdit, PaintOperation};

/// A number as it is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdjustmentNumber {
    pub label: &'static str,
    pub range: Range,
    pub start: f32,
    pub unit: &'static str,
}

#[derive(Clone, Copy)]
pub struct Adjustment {
    pub label: &'static str,
    /// Changes the height of the layer and not its color. Only objects have one.
    pub height: bool,
    pub numbers: &'static [AdjustmentNumber],
    make: fn(&[f32]) -> PaintOperation,
}
impl Adjustment {
    pub fn starts(&self) -> Vec<f32> {
        self.numbers.iter().map(|n| n.start).collect()
    }
    /// The operation for the shown numbers, one for each entry of `numbers`.
    pub fn operation(&self, shown: &[f32]) -> Option<PaintOperation> {
        (shown.len() == self.numbers.len()).then(|| (self.make)(shown))
    }
}

const fn number(
    label: &'static str,
    [min, max]: [f32; 2],
    start: f32,
    unit: &'static str,
) -> AdjustmentNumber {
    AdjustmentNumber {
        label,
        range: Range {
            min,
            max,
            step: 1.0,
            power: 1.0,
        },
        start,
        unit,
    }
}
const fn fine(number: AdjustmentNumber, step: f32, power: f32) -> AdjustmentNumber {
    let Range { min, max, .. } = number.range;
    AdjustmentNumber {
        range: Range {
            min,
            max,
            step,
            power,
        },
        ..number
    }
}
const BOTH: [f32; 2] = [-100.0, 100.0];

/// Adjustments in the order of their menu.
pub const ADJUSTMENTS: [Adjustment; 10] = [
    Adjustment {
        label: "Levels",
        height: false,
        numbers: &[
            number("Black point", [0.0, 99.0], 0.0, "%"),
            fine(number("Midtones", [0.1, 10.0], 1.0, ""), 0.01, 3.0),
            number("White point", [1.0, 100.0], 100.0, "%"),
        ],
        make: |v| {
            filter(PaintFilter::Levels {
                black: v[0] / 100.0,
                gamma: v[1],
                white: v[2] / 100.0,
            })
        },
    },
    Adjustment {
        label: "Brightness and contrast",
        height: false,
        numbers: &[
            number("Brightness", BOTH, 0.0, ""),
            number("Contrast", BOTH, 0.0, ""),
        ],
        make: |v| {
            filter(PaintFilter::BrightnessContrast {
                brightness: v[0] / 100.0,
                contrast: v[1] / 100.0,
            })
        },
    },
    Adjustment {
        label: "Hue and saturation",
        height: false,
        numbers: &[
            number("Hue", [-180.0, 180.0], 0.0, "\u{b0}"),
            number("Saturation", BOTH, 0.0, ""),
            number("Lightness", BOTH, 0.0, ""),
        ],
        make: |v| {
            filter(PaintFilter::HueSaturation {
                hue: v[0],
                saturation: v[1] / 100.0,
                lightness: v[2] / 100.0,
            })
        },
    },
    Adjustment {
        label: "Blur",
        height: false,
        numbers: &[fine(number("Radius", [0.5, 256.0], 4.0, "px"), 0.5, 2.5)],
        make: |v| filter(PaintFilter::Blur { radius: v[0] }),
    },
    Adjustment {
        label: "Sharpen",
        height: false,
        numbers: &[
            number("Amount", [0.0, 500.0], 100.0, "%"),
            fine(number("Radius", [0.5, 64.0], 2.0, "px"), 0.5, 2.0),
        ],
        make: |v| {
            filter(PaintFilter::Sharpen {
                amount: v[0] / 100.0,
                radius: v[1],
            })
        },
    },
    Adjustment {
        label: "Add noise",
        height: false,
        numbers: &[
            number("Amount", [0.0, 100.0], 20.0, "%"),
            fine(number("Grain size", [1.0, 128.0], 1.0, "px"), 1.0, 2.0),
        ],
        make: |v| {
            filter(PaintFilter::Noise {
                amount: v[0] / 100.0,
                size: v[1],
            })
        },
    },
    Adjustment {
        label: "Posterize",
        height: false,
        numbers: &[number("Steps", [2.0, 64.0], 6.0, "")],
        make: |v| {
            filter(PaintFilter::Posterize {
                steps: v[0].round() as u32,
            })
        },
    },
    Adjustment {
        label: "Height from color",
        height: true,
        numbers: &[fine(number("Height of white", BOTH, 5.0, "mm"), 0.1, 1.0)],
        // The renderer counts height in centimetres.
        make: |v| {
            height(PaintHeightEdit::FromColor {
                height: v[0] / 10.0,
            })
        },
    },
    Adjustment {
        label: "Smooth height",
        height: true,
        numbers: &[fine(number("Radius", [0.5, 256.0], 4.0, "px"), 0.5, 2.5)],
        make: |v| height(PaintHeightEdit::Smooth { radius: v[0] }),
    },
    Adjustment {
        label: "Height strength",
        height: true,
        numbers: &[number("Strength", [-400.0, 400.0], 150.0, "%")],
        make: |v| {
            height(PaintHeightEdit::Scale {
                factor: v[0] / 100.0,
            })
        },
    },
];
fn filter(filter: PaintFilter) -> PaintOperation {
    PaintOperation::Filter { filter }
}
fn height(edit: PaintHeightEdit) -> PaintOperation {
    PaintOperation::Height { edit }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_adjustment_starts_within_its_limits_and_makes_its_operation() {
        for adjustment in &ADJUSTMENTS {
            for number in adjustment.numbers {
                let range = number.range;
                assert!((range.min..=range.max).contains(&number.start));
                assert_eq!(range.snap(number.start), number.start, "{}", number.label);
            }
            let made = adjustment.operation(&adjustment.starts()).unwrap();
            let is_height = matches!(made, PaintOperation::Height { .. });
            assert_eq!(is_height, adjustment.height, "{}", adjustment.label);
            assert!(adjustment.operation(&[]).is_none());
        }
    }

    #[test]
    fn shown_numbers_become_those_of_the_renderer() {
        let made = |label: &str, shown: &[f32]| {
            let adjustment = ADJUSTMENTS.iter().find(|a| a.label == label).unwrap();
            adjustment.operation(shown).unwrap()
        };
        assert_eq!(
            made("Levels", &[10.0, 1.5, 90.0]),
            filter(PaintFilter::Levels {
                black: 0.1,
                white: 0.9,
                gamma: 1.5
            })
        );
        assert_eq!(
            made("Height from color", &[-20.0]),
            height(PaintHeightEdit::FromColor { height: -2.0 })
        );
    }
}
