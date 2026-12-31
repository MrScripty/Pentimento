//! Words and numbers of the Render page.
use crate::workspace::Tool;
use pentimento_ipc::{
    MixedLight, QueuedJob, QueuedPhase, RenderTool, SceneLightInfo, Solo, TracePass, TracePhase,
    TraceProgress,
};

pub const RENDER_TOOLS: [Tool<'static, RenderTool>; 5] = [
    Tool {
        tool: RenderTool::Select,
        label: "Select and move",
        hint: "Objects and lights are selected and moved as on the Object page.",
        key: None,
        icon: "M6 3 L6 19 L10.5 14.5 L13.5 21 L16 20 L13 13.5 L19 13.5 Z",
        group: 0,
    },
    Tool {
        tool: RenderTool::Region,
        label: "Region",
        hint: "Drag over the part of the view to trace. Click to trace everything again.",
        key: None,
        icon: "M4 8 L4 4 L8 4 M16 4 L20 4 L20 8 M20 16 L20 20 L16 20 M8 20 L4 20 L4 16 M9 9 L15 9 L15 15 L9 15 Z",
        group: 1,
    },
    Tool {
        tool: RenderTool::Focus,
        label: "Focus",
        hint: "Click what should be sharp. It switches the depth of field on.",
        key: None,
        icon: "M12 7 C18.5 7 18.5 17 12 17 C5.5 17 5.5 7 12 7 Z M12 2.5 L12 7 M12 17 L12 21.5 M2.5 12 L7 12 M17 12 L21.5 12",
        group: 1,
    },
    Tool {
        tool: RenderTool::Aim,
        label: "Aim light",
        hint: "Drag over the scene, and the selected light turns to the pointer.",
        key: None,
        icon: "M4 4 L10 4 L10 8 L4 8 Z M8 10 L16 18 M16 12.5 L16 18 L10.5 18 M4 21 L21 21",
        group: 2,
    },
    Tool {
        tool: RenderTool::Highlight,
        label: "Place highlight",
        hint: "Drag over an object, and the selected light goes where its reflection is at the pointer.",
        key: None,
        icon: "M4 20 C6 12 18 12 20 20 Z M12 10 L12 3 M8.5 11 L5 5 M15.5 11 L19 5",
        group: 2,
    },
];

/// Sizes of pictures that are often asked for.
pub const PICTURE_SIZES: [([u32; 2], &str); 7] = [
    ([1920, 1080], "1920 \u{d7} 1080, wide"),
    ([2560, 1440], "2560 \u{d7} 1440, wide"),
    ([3840, 2160], "3840 \u{d7} 2160, wide"),
    ([1280, 720], "1280 \u{d7} 720, wide"),
    ([2048, 2048], "2048 \u{d7} 2048, square"),
    ([1080, 1350], "1080 \u{d7} 1350, upright"),
    ([1080, 1920], "1080 \u{d7} 1920, upright"),
];

/// Show some lights alone, or add them to those that are, or take them out again.
pub fn toggle_solo(now: Option<&Solo>, ids: &[u32]) -> Option<Solo> {
    let mut next = now.cloned().unwrap_or_default();
    if ids.iter().all(|id| next.lights.contains(id)) {
        next.lights.retain(|id| !ids.contains(id));
    } else {
        let new = ids.iter().filter(|id| !next.lights.contains(id)).copied();
        let new: Vec<_> = new.collect();
        next.lights.extend(new);
    }
    Some(next).filter(|solo| *solo != Solo::default())
}

/// The lights with their groups: first those without one, then each group by its name.
pub fn grouped(lights: &[SceneLightInfo]) -> Vec<(Option<&str>, Vec<&SceneLightInfo>)> {
    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
    for light in lights {
        let group = light.light.group.as_deref();
        groups.entry(group).or_default().push(light);
    }
    groups.into_iter().collect()
}

/// A name that no group has yet.
pub fn new_group(lights: &[SceneLightInfo]) -> String {
    let taken = |name: &String| {
        let mut groups = lights.iter().filter_map(|l| l.light.group.as_ref());
        groups.any(|group| group == name)
    };
    let mut names = (1..).map(|i| format!("Group {i}"));
    names.find(|name| !taken(name)).unwrap_or_default()
}

/// The picture in a view of this size: as high as the view, and in its middle.
/// Gives the left and right edge, which may lie outside.
pub fn picture_edges(view: [f32; 2], picture: [u32; 2]) -> [f32; 2] {
    let half = view[1] * picture[0] as f32 / picture[1].max(1) as f32 / 2.0;
    [view[0] / 2.0 - half, view[0] / 2.0 + half]
}

/// What the traced view can show.
pub const PASSES: [(Option<TracePass>, &str); 7] = [
    (None, "Picture"),
    (Some(TracePass::Albedo), "Colors without light"),
    (Some(TracePass::Normal), "Normals"),
    (Some(TracePass::Depth), "Depth"),
    (Some(TracePass::Direct), "Direct light"),
    (Some(TracePass::Indirect), "Indirect light"),
    (Some(TracePass::Noise), "Noise"),
];

/// The groups of the Light Mixer with their lights, in the order of the list of lights.
pub fn mixed_groups(lights: &[MixedLight]) -> Vec<(Option<&str>, Vec<&MixedLight>)> {
    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
    for light in lights {
        groups
            .entry(light.group.as_deref())
            .or_default()
            .push(light);
    }
    groups.into_iter().collect()
}

/// Choices of samples for the traced view.
pub const SAMPLES: [u32; 7] = [16, 64, 256, 1024, 4096, 16_384, 65_536];

/// Pixels of the window along a side of a traced one.
pub const COARSENESS: [(u32, &str); 4] = [
    (1, "Every pixel"),
    (2, "Half resolution"),
    (4, "Quarter resolution"),
    (8, "Eighth resolution"),
];

/// What a job of the render queue is doing, in one line.
pub fn queued(job: &QueuedJob, paused: bool) -> String {
    match &job.phase {
        QueuedPhase::Waiting => "Waits".into(),
        QueuedPhase::Running { share, left, .. } => {
            let share = format!("{:.0} %", share * 100.0);
            match left {
                _ if paused => format!("Paused at {share}"),
                Some(left) => format!("{share}, about {} left", time(*left)),
                None => share,
            }
        }
        QueuedPhase::Done => "Finished".into(),
        QueuedPhase::Failed => job.message.clone().unwrap_or_else(|| "Failed".into()),
        QueuedPhase::Cancelled => "Cancelled".into(),
    }
}

fn time(seconds: f32) -> String {
    let whole = seconds as u32;
    if whole < 60 {
        format!("{whole} s")
    } else {
        format!("{}:{:02} min", whole / 60, whole % 60)
    }
}

/// How far the traced view is, in one line.
pub fn progress(now: &TraceProgress, samples: u32) -> String {
    let done = || {
        let device = &now.device;
        format!(
            "{} of {samples} samples, {}, {device}",
            now.samples,
            time(now.seconds)
        )
    };
    match now.phase {
        TracePhase::Idle => String::new(),
        TracePhase::Preparing => "Taking over the scene…".into(),
        TracePhase::Tracing => done(),
        TracePhase::Paused => format!("Paused at {}", done()),
        TracePhase::Done => format!("Finished: {}", done()),
        TracePhase::Failed => "The scene cannot be traced.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pentimento_ipc::{LightKind, LightSettings};

    #[test]
    fn lights_are_shown_alone_together_and_not_any_more() {
        let one = toggle_solo(None, &[3]).unwrap();
        assert_eq!((&one.lights[..], one.surroundings), (&[3][..], false));
        let group = toggle_solo(Some(&one), &[3, 4]).unwrap();
        assert_eq!(group.lights, [3, 4]);
        assert_eq!(toggle_solo(Some(&group), &[3, 4]), None);
        let surroundings = Solo {
            surroundings: true,
            ..one
        };
        let left = toggle_solo(Some(&surroundings), &[3]).unwrap();
        assert!(left.lights.is_empty() && left.surroundings);
    }

    #[test]
    fn lights_are_listed_by_their_groups() {
        let light = |id, group: Option<&str>| SceneLightInfo {
            id,
            name: String::new(),
            selected: false,
            light: LightSettings {
                group: group.map(Into::into),
                ..LightSettings::new(LightKind::Point)
            },
            picture: None,
        };
        let lights = [
            light(1, Some("Rims")),
            light(2, None),
            light(3, Some("Group 1")),
            light(4, Some("Rims")),
        ];
        let listed: Vec<_> = grouped(&lights)
            .into_iter()
            .map(|(name, lights)| (name, lights.iter().map(|l| l.id).collect::<Vec<_>>()))
            .collect();
        let expected = [
            (None, vec![2]),
            (Some("Group 1"), vec![3]),
            (Some("Rims"), vec![1, 4]),
        ];
        assert_eq!(listed, expected);
        assert_eq!(new_group(&lights), "Group 2");
    }

    #[test]
    fn the_picture_is_as_high_as_the_view() {
        assert_eq!(picture_edges([1000., 500.], [100, 100]), [250., 750.]);
        assert_eq!(picture_edges([500., 500.], [200, 100]), [-250., 750.]);
    }

    #[test]
    fn progress_tells_samples_time_and_device() {
        let mut now = TraceProgress {
            phase: TracePhase::Tracing,
            samples: 12,
            seconds: 75.9,
            device: "CPU".into(),
            ..Default::default()
        };
        assert_eq!(progress(&now, 256), "12 of 256 samples, 1:15 min, CPU");
        (now.phase, now.seconds) = (TracePhase::Paused, 9.0);
        assert_eq!(progress(&now, 256), "Paused at 12 of 256 samples, 9 s, CPU");
        assert_eq!(progress(&TraceProgress::default(), 256), "");
    }
}
