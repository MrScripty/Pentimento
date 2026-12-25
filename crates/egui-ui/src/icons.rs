//! Tool outlines from the shared catalog and marks of the interface, drawn as lines.
use crate::egui::{self, Pos2, Rect, Stroke, epaint::CubicBezierShape};

/// Path data is written for a box of this size.
const BOX: f32 = 24.0;

/// One stroke of an icon in box coordinates.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Segment {
    Line([Pos2; 2]),
    Curve([Pos2; 4]),
}

/// Reads absolute `M`, `L`, `C` and `Z`; anything else ends the icon.
pub(crate) fn parse(path: &str) -> Vec<Segment> {
    let mut tokens = path.split_whitespace().flat_map(|word| {
        // Commands may touch their first number, as in `M3 17`.
        let split = usize::from(word.starts_with(|c: char| c.is_ascii_alphabetic()));
        [&word[..split], &word[split..]]
    });
    let mut tokens = std::iter::from_fn(|| tokens.find(|t| !t.is_empty()));
    let mut segments = Vec::new();
    let (mut start, mut at) = (Pos2::ZERO, Pos2::ZERO);
    while let Some(command) = tokens.next() {
        let count = match command {
            "M" | "L" => 1,
            "C" => 3,
            "Z" => 0,
            _ => break,
        };
        let mut points = [Pos2::ZERO; 3];
        for point in &mut points[..count] {
            let mut number = || tokens.next()?.parse::<f32>().ok();
            let (Some(x), Some(y)) = (number(), number()) else {
                return segments;
            };
            *point = egui::pos2(x, y);
        }
        let from = at;
        match command {
            "M" => (start, at) = (points[0], points[0]),
            "L" => {
                at = points[0];
                segments.push(Segment::Line([from, at]));
            }
            "C" => {
                at = points[2];
                segments.push(Segment::Curve([from, points[0], points[1], at]));
            }
            _ => {
                at = start;
                segments.push(Segment::Line([from, at]));
            }
        }
    }
    segments
}

/// Marks of the interface, in the same line style as the tool icons of the catalog.
/// They are those of `ui/src/lib/components/studio/Icon.svelte`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Eye,
    ClosedEye,
    Lock,
    Unlock,
    AlphaLock,
    Add,
    Duplicate,
    Merge,
    Trash,
    Mask,
    Down,
    Up,
    Right,
    Swap,
    Undo,
    Redo,
    Close,
    Search,
    Frame,
    Graph,
    Reset,
    /// Two lines to take a row by.
    Grip,
}
impl Mark {
    pub(crate) const fn path(self) -> &'static str {
        match self {
            Self::Eye => {
                "M2.5 12 C6 6 18 6 21.5 12 C18 18 6 18 2.5 12 Z M12 9 C16 9 16 15 12 15 C8 15 8 9 12 9 Z"
            }
            Self::ClosedEye => {
                "M2.5 11 C6 16 18 16 21.5 11 M6 14 L4 17 M12 15.5 L12 19 M18 14 L20 17"
            }
            Self::Lock => {
                "M6 11 L18 11 L18 20 L6 20 Z M8.5 11 L8.5 8 C8.5 3.5 15.5 3.5 15.5 8 L15.5 11"
            }
            Self::Unlock => "M6 11 L18 11 L18 20 L6 20 Z M8.5 11 L8.5 7 C8.5 3 15 3 15.5 6",
            Self::AlphaLock => {
                "M4 4 L20 4 L20 20 L4 20 Z M4 12 L20 12 M12 4 L12 20 M4 8 L12 8 M12 16 L20 16 M8 4 L8 12 M16 12 L16 20"
            }
            Self::Add => "M12 5 L12 19 M5 12 L19 12",
            Self::Duplicate => "M8 8 L20 8 L20 20 L8 20 Z M16 8 L16 4 L4 4 L4 16 L8 16",
            Self::Merge => "M12 3 L12 13 M8 9.5 L12 13.5 L16 9.5 M4 18 L20 18",
            Self::Trash => "M5 7 L19 7 M9 7 L9 4 L15 4 L15 7 M7 7 L8 20 L16 20 L17 7",
            Self::Mask => {
                "M4 5 L20 5 L20 19 L4 19 Z M12 8 C17.5 8 17.5 16 12 16 C6.5 16 6.5 8 12 8 Z"
            }
            Self::Down => "M7 10 L12 15 L17 10",
            Self::Up => "M7 14 L12 9 L17 14",
            Self::Right => "M10 7 L15 12 L10 17",
            Self::Swap => "M8 5 L4 9 L8 13 M4 9 L16 9 M16 11 L20 15 L16 19 M20 15 L8 15",
            Self::Undo => "M9 5 L4 10 L9 15 M4 10 L14 10 C21 10 21 19 14 19 L10 19",
            Self::Redo => "M15 5 L20 10 L15 15 M20 10 L10 10 C3 10 3 19 10 19 L14 19",
            Self::Close => "M6 6 L18 18 M18 6 L6 18",
            Self::Search => {
                "M10.5 5 C17.5 5 17.5 16 10.5 16 C3.5 16 3.5 5 10.5 5 Z M14.7 14.7 L20 20"
            }
            Self::Frame => {
                "M4 9 L4 4 L9 4 M15 4 L20 4 L20 9 M20 15 L20 20 L15 20 M9 20 L4 20 L4 15 M9 9 L15 9 L15 15 L9 15 Z"
            }
            Self::Graph => {
                "M3 5 L9 5 L9 10 L3 10 Z M15 14 L21 14 L21 19 L15 19 Z M9 7.5 C14 7.5 10 16.5 15 16.5"
            }
            Self::Reset => "M6 6 L6 11 L11 11 M6.5 10.5 C9 4 19 5 19 12.5 C19 20 8.5 21 6 15",
            Self::Grip => "M6 9 L18 9 M6 15 L18 15",
        }
    }
}

/// Draws path data that is written for a box of `size` into a rectangle.
pub(crate) fn draw_in(
    painter: &egui::Painter,
    rect: Rect,
    size: egui::Vec2,
    path: &str,
    stroke: Stroke,
) {
    let scale = (rect.size() / size).min_elem();
    let place = |p: Pos2| rect.center() + (p.to_vec2() - size / 2.0) * scale;
    let mut line: Vec<Pos2> = Vec::new();
    let finish = |line: &mut Vec<Pos2>| {
        let points = std::mem::take(line);
        if points.len() > 2 && points.first() == points.last() {
            painter.add(egui::Shape::closed_line(points, stroke));
        } else if points.len() > 1 {
            painter.add(egui::Shape::line(points, stroke));
        }
    };
    // Segments that follow each other become one line, so that corners join.
    for segment in parse(path) {
        let from = match &segment {
            Segment::Line(points) => place(points[0]),
            Segment::Curve(points) => place(points[0]),
        };
        if line.last() != Some(&from) {
            finish(&mut line);
            line.push(from);
        }
        match segment {
            Segment::Line(points) => line.push(place(points[1])),
            Segment::Curve(points) => {
                let curve = CubicBezierShape::from_points_stroke(
                    points.map(place),
                    false,
                    egui::Color32::TRANSPARENT,
                    stroke,
                );
                let steps = 10;
                line.extend((1..=steps).map(|i| curve.sample(i as f32 / steps as f32)));
            }
        }
    }
    finish(&mut line);
}
pub(crate) fn draw(painter: &egui::Painter, rect: Rect, path: &str, stroke: Stroke) {
    draw_in(painter, rect, egui::Vec2::splat(BOX), path, stroke);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pentimento_ipc::{PaintTool, SculptTool};

    #[test]
    fn every_catalog_icon_is_read_to_its_end_and_stays_in_its_box() {
        let icons = SculptTool::SHELF
            .iter()
            .map(|t| t.icon())
            .chain(PaintTool::STRIP.iter().map(|t| t.icon()))
            .chain([Mark::Eye, Mark::Graph, Mark::Reset, Mark::Grip].map(Mark::path));
        for icon in icons {
            let segments = parse(icon);
            let drawn = icon.matches(['L', 'C', 'Z']).count();
            assert_eq!(segments.len(), drawn, "{icon}");
            let inside = |p: &Pos2| (0.0..=BOX).contains(&p.x) && (0.0..=BOX).contains(&p.y);
            assert!(segments.iter().all(|segment| match segment {
                Segment::Line(points) => points.iter().all(inside),
                Segment::Curve(points) => points.iter().all(|p| p.x.is_finite()),
            }));
        }
        assert_eq!(parse("M1 2 Q3 4"), []);
    }
}
