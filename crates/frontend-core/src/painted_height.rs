//! Words and suggestions for showing painted height and turning it into geometry.
use crate::numbers::grouped;
use pentimento_ipc::{PaintedHeightInfo, PaintedHeightView};

/// Ways to show the height, with what each one does.
pub const VIEWS: [(PaintedHeightView, &str, &str); 3] = [
    (
        PaintedHeightView::Hidden,
        "Off",
        "Does not show the height.",
    ),
    (
        PaintedHeightView::Relief,
        "Shading",
        "Shows the height as light and shade. The surface keeps its shape.",
    ),
    (
        PaintedHeightView::Displaced,
        "Real shape",
        "Moves the shown surface, so its outline and shadows follow. The geometry of the object stays as it is.",
    ),
];

/// Most triangles that baking suggests on its own.
const SUGGESTED: usize = 2_000_000;

/// The finest detail that the texture can fill without making a very heavy object, as a
/// place in the `faces` of the object.
pub fn suggested_detail(object: &PaintedHeightInfo) -> u32 {
    let fits = |(_, faces): &(u32, &usize)| **faces <= SUGGESTED;
    let useful = (0..=object.detailed).zip(&object.faces);
    useful.filter(fits).last().map_or(0, |(splits, _)| splits)
}

/// The detail that was chosen, or else the suggested one.
pub fn detail(object: &PaintedHeightInfo, chosen: Option<u32>) -> u32 {
    let finest = object.faces.len().saturating_sub(1) as u32;
    chosen
        .unwrap_or_else(|| suggested_detail(object))
        .min(finest)
}

/// What each detail is called, in the order of `faces`.
pub fn details(object: &PaintedHeightInfo) -> impl Iterator<Item = (u32, String)> + '_ {
    (0..).zip(&object.faces).map(|(splits, faces)| {
        let start = if splits == 0 { "As it is" } else { "Finer" };
        let all = if splits == object.detailed {
            ", all details"
        } else {
            ""
        };
        let faces = grouped(*faces as u64);
        (splits, format!("{start}: {faces} triangles{all}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(faces: &[usize], detailed: u32) -> PaintedHeightInfo {
        PaintedHeightInfo {
            faces: faces.into(),
            detailed,
            ..Default::default()
        }
    }

    #[test]
    fn the_suggested_detail_fills_the_texture_but_stays_light() {
        let bust = object(&[20_000, 80_000, 320_000, 1_280_000], 2);
        assert_eq!(suggested_detail(&bust), 2, "finer than the texture is idle");
        let cube = object(&[12, 48, 3_145_728, 12_582_912], 3);
        assert_eq!(suggested_detail(&cube), 1);
        assert_eq!(suggested_detail(&object(&[5_000_000], 0)), 0);
        assert_eq!(suggested_detail(&object(&[], 0)), 0);
    }

    #[test]
    fn a_chosen_detail_stays_within_what_the_object_offers() {
        let bust = object(&[20_000, 80_000, 320_000], 1);
        assert_eq!(detail(&bust, None), 1);
        assert_eq!(detail(&bust, Some(0)), 0);
        assert_eq!(detail(&bust, Some(7)), 2);
        assert_eq!(detail(&object(&[], 0), Some(3)), 0);
    }

    #[test]
    fn details_are_told_in_triangles() {
        let names: Vec<_> = details(&object(&[20_000, 80_000], 1)).collect();
        assert_eq!(names[0], (0, "As it is: 20,000 triangles".into()));
        assert_eq!(names[1], (1, "Finer: 80,000 triangles, all details".into()));
    }
}
