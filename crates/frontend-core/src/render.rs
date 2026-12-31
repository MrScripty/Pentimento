//! Words and numbers of the Render page.
use crate::workspace::Tool;
use pentimento_ipc::{RenderTool, TracePhase, TraceProgress};

pub const RENDER_TOOLS: [Tool<'static, RenderTool>; 3] = [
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
];

/// Choices of samples for the traced view.
pub const SAMPLES: [u32; 7] = [16, 64, 256, 1024, 4096, 16_384, 65_536];

/// Pixels of the window along a side of a traced one.
pub const COARSENESS: [(u32, &str); 4] = [
    (1, "Every pixel"),
    (2, "Half resolution"),
    (4, "Quarter resolution"),
    (8, "Eighth resolution"),
];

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
