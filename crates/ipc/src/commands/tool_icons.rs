//! Outlines of the tool icons, shared by every frontend.
//!
//! Each is SVG path data in a 24 by 24 box, drawn as a line without filling, and
//! uses only absolute `M`, `L`, `C` and `Z`. Sculpt icons show the surface in
//! cross-section, in the shape the tool leaves behind.
use super::{MeshEditTool, PaintTool, SculptTool};

impl SculptTool {
    pub fn icon(self) -> &'static str {
        match self {
            Self::Push => "M3 17 L6 17 C9.5 17 9.5 7 12 7 C14.5 7 14.5 17 18 17 L21 17",
            Self::Pull => "M3 17 L6 17 C9.5 17 9.5 9 12 9 C14.5 9 14.5 17 18 17 L21 17 M12 3 L12 6",
            Self::DrawSharp => "M3 17 L8.5 17 L12 5 L15.5 17 L21 17",
            Self::Clay => {
                "M3 17 L5 17 C7 17 7 11 9 11 L15 11 C17 11 17 17 19 17 L21 17 M9 14 L15 14"
            }
            Self::ClayStrips => "M3 18 L5 18 L5 14 L9 14 L9 10 L13 10 L13 6 L18 6 L18 18 L21 18",
            Self::Layer => "M3 18 L7 18 L7 11 L17 11 L17 18 L21 18 M4 7 L20 7",
            Self::Inflate => {
                "M3 19 L7 19 C5 14 7 10 12 10 C17 10 19 14 17 19 L21 19 M12 7 L12 3.5 M6.5 8.5 L4 6 M17.5 8.5 L20 6"
            }
            Self::Blob => "M3 19 L9 19 C4.5 16 5.5 6 12 6 C18.5 6 19.5 16 15 19 L21 19",
            Self::Crease => "M3 8 L7 8 C10.5 8 11.5 13 12 19 C12.5 13 13.5 8 17 8 L21 8",
            Self::Smooth => "M3 9 L6 5 L9 10 L12 5 L15 10 L18 5 L21 9 M3 18 C9 15 15 15 21 18",
            Self::Flatten => {
                "M3 18 C6 18 6 13 8 13 L16 13 C18 13 18 18 21 18 M12 3 L12 9 M9 6.5 L12 9.5 L15 6.5"
            }
            Self::Fill => {
                "M3 9 L6 9 C9 9 9 18 12 18 C15 18 15 9 18 9 L21 9 M8.5 12 L15.5 12 M10 15 L14 15"
            }
            Self::Scrape => {
                "M3 17 L6 17 C8 17 8 11 9.5 11 L14.5 11 C16 11 16 17 18 17 L21 17 M4 11 L6 11 M18 11 L20 11 M9.5 7 L14.5 7 M11 4 L13 4"
            }
            Self::Pinch => {
                "M3 19 L8 19 C11 19 12 14 12 8 C12 14 13 19 16 19 L21 19 M3 11 L8 11 M5.5 8.5 L8 11 L5.5 13.5 M21 11 L16 11 M18.5 8.5 L16 11 L18.5 13.5"
            }
            Self::Grab => {
                "M3 19 L6 19 C10 19 9 11 15 10 C14 14 15 19 18 19 L21 19 M11 5 L19 5 M16 2.5 L19 5 L16 7.5"
            }
            Self::ElasticGrab => {
                "M3 19 C8 19 9 11 12 11 C15 11 16 19 21 19 M12 8 L12 3 M9.5 5.5 L12 3 L14.5 5.5"
            }
            Self::SnakeHook => {
                "M3 20 L5 20 C9 20 8.5 13 9.5 9.5 C11 4 19 3 19.5 8 C19.8 11 16 11 16 8.5 M21 20 L17 20 C13.5 20 13 15 14 11"
            }
            Self::Thumb => {
                "M3 18 L6 18 C9 18 9 12 13 12 C17 12 17 18 19 18 L21 18 M5 8 C9 4.5 14 5 18 7.5 M14.5 8.5 L18.2 7.6 L17 4"
            }
            Self::Nudge => {
                "M3 18 L9 18 C12 18 11 10 14.5 10 C18 10 17 18 20 18 L21 18 M3 11 L8.5 11 M6 8.5 L8.5 11 L6 13.5"
            }
            Self::Twist => {
                "M18 6 C15 3 9 3 6 7 C3 11 5 18 11 19 C16 20 19 16 18 12.5 C17 9 12 8.5 10.5 11 C9.5 13 11 15 13 14 M18.5 2.5 L18.2 6.3 L14.4 6"
            }
            Self::Mask => {
                "M4 5 C8 7 16 7 20 5 C21 13 17 19.5 12 20 C7 19.5 3 13 4 5 Z M7.5 11 L10.5 12 M16.5 11 L13.5 12"
            }
        }
    }
}

impl PaintTool {
    pub fn icon(self) -> &'static str {
        match self {
            Self::Brush => {
                "M10.5 12.5 L18.5 4 C19.5 3 21 4.5 20 5.5 L12 14 M10.5 12.5 C7 12 6 14.5 6 16.5 C6 18.5 4.5 19.5 3 20 C7 21.5 12.5 20 12 14 Z"
            }
            Self::Eraser => {
                "M8 20 L3.5 15.5 L14.5 4.5 L20.5 10.5 L11 20 Z M8.5 10.5 L14.5 16.5 M8 20 L20 20"
            }
            Self::Smudge => {
                "M9 14 L9 5 C9 3 12 3 12 5 L12 11 L16 12 C19 12.8 19 15 18.5 17 L17.5 21 L10.5 21 L6 15.5 C4.5 13.5 7 12 9 14 Z M3 7 L6 7 M3 4 L6 4"
            }
            Self::Blur => {
                "M12 3 C15 8 18 11 18 15 C18 18.5 15.5 21 12 21 C8.5 21 6 18.5 6 15 C6 11 9 8 12 3 Z"
            }
            Self::Sharpen => "M12 4 L20 20 L4 20 Z M12 4 L12 20",
            Self::Clone => {
                "M5 20 L19 20 M6 16.5 L18 16.5 L18 13 L14 13 C14 10 15.5 9 15.5 7 C15.5 5 14 3.5 12 3.5 C10 3.5 8.5 5 8.5 7 C8.5 9 10 10 10 13 L6 13 Z"
            }
            Self::Dodge => {
                "M12 8 C14.2 8 16 9.8 16 12 C16 14.2 14.2 16 12 16 C9.8 16 8 14.2 8 12 C8 9.8 9.8 8 12 8 Z M12 2.5 L12 5 M12 19 L12 21.5 M2.5 12 L5 12 M19 12 L21.5 12 M5.3 5.3 L7 7 M17 17 L18.7 18.7 M5.3 18.7 L7 17 M17 7 L18.7 5.3"
            }
            Self::Burn => {
                "M12 3 C13 8 18 10 18 15 C18 18.5 15.5 21 12 21 C8.5 21 6 18.5 6 15 C6 13 7 11.5 8 10.5 C8.3 12.5 9.3 13.2 10.5 13 C10.3 9 10.5 6 12 3 Z"
            }
            Self::Fill => {
                "M10.5 4 L18.5 12 L10.5 20 L3 12.5 Z M3.2 12.3 L18.2 12.3 M10.5 4 L8.5 2 M20.5 15 C21.5 17 22 18 22 19 C22 20 21.3 20.7 20.5 20.7 C19.7 20.7 19 20 19 19 C19 18 19.5 17 20.5 15 Z"
            }
            Self::Gradient => {
                "M3.5 5 L20.5 5 L20.5 19 L3.5 19 Z M5.5 5 L5.5 19 M7.5 5 L7.5 19 M10 5 L10 19 M13 5 L13 19 M16.5 5 L16.5 19"
            }
            Self::Picker => {
                "M14.5 6 L16.8 3.7 C18.5 2 22 5.5 20.3 7.2 L18 9.5 M12.8 5 L19 11.2 M14.3 6.5 L5.5 15.3 L4 20 L8.7 18.5 L17.5 9.7"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_stays_in_its_box_and_uses_the_promised_commands() {
        let icons = SculptTool::SHELF
            .iter()
            .map(|t| t.icon())
            .chain(PaintTool::STRIP.iter().map(|t| t.icon()));
        for icon in icons {
            let mut wanted = 0;
            let mut numbers = 0;
            for part in icon.split_whitespace() {
                let (command, number) = match part.chars().next() {
                    Some(c) if c.is_ascii_uppercase() => (Some(c), &part[1..]),
                    _ => (None, part),
                };
                if let Some(command) = command {
                    assert_eq!(numbers, wanted, "{icon}");
                    numbers = 0;
                    wanted = match command {
                        'M' | 'L' => 2,
                        'C' => 6,
                        'Z' => 0,
                        other => panic!("{other} in {icon}"),
                    };
                }
                if !number.is_empty() {
                    let value: f32 = number.parse().expect(icon);
                    assert!((0.0..=24.0).contains(&value), "{icon}");
                    numbers += 1;
                }
            }
            assert_eq!(numbers, wanted, "{icon}");
        }
    }
}

impl MeshEditTool {
    pub fn icon(self) -> &'static str {
        match self {
            Self::Select => "M6 3 L18 13 L12.5 13.5 L15.5 20 L13 21 L10 14.5 L6 18 Z",
            Self::Move => {
                "M12 3 L12 21 M3 12 L21 12 M9.5 5.5 L12 3 L14.5 5.5 M9.5 18.5 L12 21 L14.5 18.5 M5.5 9.5 L3 12 L5.5 14.5 M18.5 9.5 L21 12 L18.5 14.5"
            }
            Self::Rotate => {
                "M19 8 C16 3 8 3 5 8 C2 14 6 20 12 20 C16 20 19 17.5 20 14 M19.5 3.5 L19 8.3 L14.3 7.5"
            }
            Self::Scale => "M4 13 L11 13 L11 20 L4 20 Z M14 4 L20 4 L20 10 M20 4 L13 11",
            Self::Extrude => {
                "M4 14 L12 18 L20 14 M4 14 L4 18 L12 22 L20 18 L20 14 M12 13 L12 3 M9 6 L12 3 L15 6"
            }
            Self::Inset => {
                "M4 4 L20 4 L20 20 L4 20 Z M8.5 8.5 L15.5 8.5 L15.5 15.5 L8.5 15.5 Z M4 4 L8.5 8.5 M20 4 L15.5 8.5 M20 20 L15.5 15.5 M4 20 L8.5 15.5"
            }
            Self::Bevel => {
                "M4 20 L4 11 L11 4 L20 4 L20 20 Z M4 11 L12 12 M11 4 L12 12 M12 12 L20 20"
            }
            Self::LoopCut => {
                "M4 4 L20 4 L20 20 L4 20 Z M12 2 L12 6 M12 8.5 L12 11 M12 13 L12 15.5 M12 18 L12 22"
            }
            Self::Knife => "M4 20 L13 11 M13 11 L19 4 C21 7 20 11 16 14 Z",
        }
    }
}
