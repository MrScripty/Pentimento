//! What a rebuild of the object reached, in words.

use sculpting::{ChunkedMesh, Rebuild, Rebuilt, SculptingPipeline};

/// Tells whether an object changed: steps that can be undone and redone, and faces.
pub(crate) type State = [usize; 3];

pub(super) fn state(pipeline: &SculptingPipeline, mesh: &ChunkedMesh) -> State {
    let history = pipeline.history_status();
    [
        history.undo_strokes,
        history.redo_strokes,
        mesh.total_face_count(),
    ]
}

/// A number with a comma after every three digits.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let parts: Vec<&str> = digits
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|part| std::str::from_utf8(part).expect("digits"))
        .collect();
    parts.join(",")
}

/// A share in percent with two digits that count.
fn percent(share: f32) -> String {
    let percent = share * 100.0;
    let places = match percent {
        p if p < 1e-4 => return "0%".into(),
        p => (1 - p.log10().floor() as i32).clamp(0, 5),
    };
    format!("{percent:.*}%", places as usize)
}

/// What came out of a rebuild of an object with `before` triangles.
pub(super) fn describe(made: &Rebuilt, asked: &Rebuild, before: usize) -> String {
    let (quads, wanted) = match asked {
        Rebuild::Flow(settings, _) => (true, settings.deviation),
        Rebuild::Reduce(settings) => (settings.quads, settings.deviation),
    };
    let triangles = made.mesh.total_face_count();
    let four_sided = made.mesh.quad_count();
    let faces = triangles - four_sided;
    let mut text = match quads {
        true if four_sided == faces => format!("{} quads", grouped(four_sided)),
        true => {
            let [faces, four_sided] = [faces, four_sided].map(grouped);
            format!("{faces} faces, {four_sided} of them quads")
        }
        false => format!("{} faces", grouped(triangles)),
    };
    let away = percent(made.deviation);
    match wanted.filter(|wanted| made.deviation > *wanted) {
        None => text += &format!(", at most {away} of the object's size from the original."),
        Some(wanted) => {
            text += &format!(
                ". The largest distance of {} could not be kept: some places are {away} of the \
                 object's size away.",
                percent(wanted)
            );
        }
    }
    if let Rebuild::Reduce(settings) = asked
        && wanted.is_none()
        && triangles as f32 > before as f32 * settings.keep * 1.15
    {
        text += " More faces were left than asked for: borders, sharp edges, texture seams or \
                 the mask need them.";
    }
    if quads && (four_sided as f32) < faces as f32 * 0.85 {
        text += " Its triangles did not fit into quads well. Remesh to quads gives cleaner rows.";
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_easy_to_read() {
        assert_eq!(grouped(7), "7");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(percent(0.001234), "0.12%");
        assert_eq!(percent(0.0000562), "0.0056%");
        assert_eq!(percent(0.123), "12%");
        assert_eq!(percent(0.0), "0%");
    }
}
