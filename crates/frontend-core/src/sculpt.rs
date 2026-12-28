//! Sculpt operation settings that are local to a workspace. A preview
//! and a final command must describe the same shape.
use pentimento_ipc::{
    SculptAxis, SculptFalloff, SculptFilter, SculptFlowSettings, SculptOperation, SculptRebuild,
    SculptShading,
};

/// Numbers of operations that were not sent yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sculpt {
    pub faces: f32,
    pub keep: f32,
    pub side: (SculptAxis, bool),
    pub filter: SculptFilter,
    pub amount: f32,
    pub flow: SculptFlowSettings,
    pub flow_goal: Goal,
    /// Quads or triangles, if the user chose. Quads stay quads otherwise.
    pub into_quads: Option<bool>,
    pub reduce_goal: Goal,
    /// The rebuild that was sent to be tried last, for each kind.
    pub tried: [Option<SculptRebuild>; 2],
}

/// Whether the distance from the shape decides how many faces are made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Goal {
    pub by_distance: bool,
    /// In percent of the longest side of the object.
    pub distance: f32,
}
impl Default for Goal {
    fn default() -> Self {
        Self {
            by_distance: false,
            distance: 0.1,
        }
    }
}
impl Default for Sculpt {
    fn default() -> Self {
        Self {
            faces: 100_000.0,
            keep: 0.5,
            side: (SculptAxis::X, true),
            filter: SculptFilter::Smooth,
            amount: 0.5,
            flow: SculptFlowSettings::default(),
            flow_goal: Goal::default(),
            into_quads: None,
            reduce_goal: Goal::default(),
            tried: [None; 2],
        }
    }
}

/// Shapes of the falloff in a box of 30 by 20.
pub const FALLOFFS: [(SculptFalloff, &str, &str); 5] = [
    (
        SculptFalloff::Smooth,
        "Smooth falloff",
        "M2 17 C9 17 9 3 15 3 C21 3 21 17 28 17",
    ),
    (
        SculptFalloff::Sphere,
        "Round falloff",
        "M2 17 C2 -1.5 28 -1.5 28 17",
    ),
    (
        SculptFalloff::Linear,
        "Straight falloff",
        "M2 17 L15 3 L28 17",
    ),
    (
        SculptFalloff::Sharp,
        "Sharp falloff",
        "M2 17 C12 16 14 10 15 3 C16 10 18 16 28 17",
    ),
    (
        SculptFalloff::Constant,
        "No falloff",
        "M2 17 L4 17 L4 4 L26 4 L26 17 L28 17",
    ),
];

pub const SIDES: [((SculptAxis, bool), &str); 6] = [
    ((SculptAxis::X, true), "Copy X+ side over"),
    ((SculptAxis::X, false), "Copy X− side over"),
    ((SculptAxis::Y, true), "Copy Y+ side over"),
    ((SculptAxis::Y, false), "Copy Y− side over"),
    ((SculptAxis::Z, true), "Copy Z+ side over"),
    ((SculptAxis::Z, false), "Copy Z− side over"),
];

pub fn mask_actions(masked: bool) -> [(&'static str, bool, SculptOperation); 7] {
    [
        ("Clear", masked, SculptOperation::ClearMask),
        ("Invert", true, SculptOperation::InvertMask),
        ("Mask all", true, SculptOperation::FillMask),
        ("Soften", masked, SculptOperation::BlurMask),
        ("Sharpen", masked, SculptOperation::SharpenMask),
        ("Grow", masked, SculptOperation::GrowMask),
        ("Shrink", masked, SculptOperation::ShrinkMask),
    ]
}

pub const FILTERS: [(SculptFilter, &str); 5] = [
    (SculptFilter::Smooth, "Smooth"),
    (SculptFilter::Sharpen, "Sharpen"),
    (SculptFilter::Inflate, "Inflate"),
    (SculptFilter::Relax, "Even out triangles"),
    (SculptFilter::Noise, "Roughen"),
];

pub const SHADINGS: [(SculptShading, &str); 5] = [
    (SculptShading::Object, "Own material"),
    (SculptShading::Clay, "Clay"),
    (SculptShading::Wax, "Red wax"),
    (SculptShading::Metal, "Dark metal"),
    (SculptShading::Normals, "Surface direction"),
];

impl Goal {
    pub fn deviation(self) -> Option<f32> {
        self.by_distance.then_some(self.distance / 100.)
    }

    pub fn flow(self, mut settings: SculptFlowSettings, masked: bool) -> SculptFlowSettings {
        settings.finer_in_mask &= masked;
        settings.finer_at_edges &= settings.sharp_edges;
        settings.deviation = self.deviation();
        settings
    }
}

impl Sculpt {
    pub fn reduction(&self, has_quads: bool) -> SculptRebuild {
        SculptRebuild::Reduce {
            ratio: self.keep,
            quads: self.into_quads.unwrap_or(has_quads),
            deviation: self.reduce_goal.deviation(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_available_features_control_a_rebuild() {
        let mut tools = Sculpt::default();
        assert_eq!(
            tools.reduction(true),
            SculptRebuild::Reduce {
                ratio: 0.5,
                quads: true,
                deviation: None
            }
        );
        tools.into_quads = Some(false);
        tools.reduce_goal = Goal {
            by_distance: true,
            distance: 0.25,
        };
        assert_eq!(
            tools.reduction(true),
            SculptRebuild::Reduce {
                ratio: 0.5,
                quads: false,
                deviation: Some(0.0025)
            }
        );
        tools.flow.finer_in_mask = true;
        tools.flow.finer_at_edges = true;
        tools.flow.sharp_edges = false;
        let preview = tools.flow_goal.flow(tools.flow, false);
        assert!(!preview.finer_in_mask && !preview.finer_at_edges);
        tools.flow.sharp_edges = true;
        let next = tools.flow_goal.flow(tools.flow, true);
        assert!(next.finer_in_mask && next.finer_at_edges);
    }
}
