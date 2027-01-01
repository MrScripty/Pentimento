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

pub(crate) use pentimento_frontend_core::icons::Mark;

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
            .chain(
                [
                    Mark::Eye,
                    Mark::Graph,
                    Mark::Reset,
                    Mark::Grip,
                    Mark::Solo,
                    Mark::Camera,
                ]
                .map(Mark::path),
            );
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
