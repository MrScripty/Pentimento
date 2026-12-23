//! Tool outlines from the shared catalog, drawn as lines.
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

pub(crate) fn draw(painter: &egui::Painter, rect: Rect, path: &str, stroke: Stroke) {
    let scale = rect.width().min(rect.height()) / BOX;
    let place = |p: Pos2| rect.center() + (p - egui::pos2(BOX / 2.0, BOX / 2.0)) * scale;
    for segment in parse(path) {
        match segment {
            Segment::Line(points) => {
                painter.line_segment(points.map(place), stroke);
            }
            Segment::Curve(points) => {
                painter.add(CubicBezierShape::from_points_stroke(
                    points.map(place),
                    false,
                    egui::Color32::TRANSPARENT,
                    stroke,
                ));
            }
        }
    }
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
            .chain(PaintTool::STRIP.iter().map(|t| t.icon()));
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
