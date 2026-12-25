//! Materials to start from, stored as the graphs an artist could have made.
//!
//! They are the same documents that projects hold, so one can be opened, changed
//! and learned from like any other.

use super::document::MaterialGraph;

#[derive(Clone, Copy, Debug)]
pub struct BuiltIn {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    source: &'static str,
}

impl BuiltIn {
    pub fn graph(&self) -> MaterialGraph {
        serde_json::from_str(self.source).expect("tests read every built-in material")
    }
}

macro_rules! built_in {
    ($key:literal, $label:literal, $hint:literal) => {
        BuiltIn {
            key: $key,
            label: $label,
            hint: $hint,
            source: include_str!(concat!("materials/", $key, ".json")),
        }
    };
}

static MATERIALS: &[BuiltIn] = &[
    built_in!(
        "worn_paint",
        "Worn painted metal",
        "Paint chipped off at the edges, with rust beneath."
    ),
    built_in!(
        "brushed_metal",
        "Brushed metal",
        "Fine streaks around the object, as from a lathe."
    ),
    built_in!(
        "old_copper",
        "Old copper",
        "Green in the hollows and polished at the edges."
    ),
    built_in!(
        "wood",
        "Wood",
        "Yearly rings and pores, cut from one trunk."
    ),
    built_in!("leather", "Leather", "Pebbled grain, worn at the edges."),
    built_in!("marble", "Marble", "Polished stone with grey veins."),
    built_in!(
        "mossy_rock",
        "Mossy rock",
        "Cracked stone with moss on top and in the corners."
    ),
    built_in!("snowy_rock", "Snowy rock", "Dark stone with snow on top."),
    built_in!(
        "concrete",
        "Concrete",
        "Rough grey with small holes and stains."
    ),
    built_in!("bricks", "Bricks", "Uneven old bricks with mortar."),
    built_in!(
        "ceramic_tiles",
        "Ceramic tiles",
        "Glazed six-sided tiles, dirty in the corners."
    ),
    built_in!(
        "dusty_plastic",
        "Dusty plastic",
        "Glossy plastic under dust that has settled on top."
    ),
    built_in!(
        "skin",
        "Skin",
        "Light spreads below it and glows through thin parts."
    ),
    built_in!("wax", "Wax", "Light goes deep into it, as into a candle."),
    built_in!(
        "leaf",
        "Leaf",
        "A thin green leaf that light shines through."
    ),
];

pub fn built_in_materials() -> &'static [BuiltIn] {
    MATERIALS
}
