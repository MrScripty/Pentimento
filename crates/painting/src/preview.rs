//! Sample strokes for choosing a brush, drawn by the engine that will paint.
use crate::brush::BrushPreset;
use crate::pipeline::PaintingPipeline;

/// Coverage of a sample stroke, `width * height` bytes from the top left.
///
/// The brush is scaled so its stroke fills the height; only its character shows,
/// not its size. Pressure rises and falls along the stroke.
pub fn stroke_preview(brush: &BrushPreset, width: u32, height: u32) -> Vec<u8> {
    const STEPS: u32 = 40;
    let (w, h) = (width as f32, height as f32);
    let spread = 1.0 + brush.dynamics.scatter.max(0.0);
    let diameter = (h * 0.62 / spread).max(1.0);
    let scale = diameter / brush.max_size.max(1.0);
    let mut sample = brush.clone();
    sample.base_size = diameter;
    sample.max_size = diameter;
    sample.min_size = (brush.min_size * scale).min(diameter);
    // Faint brushes build up over many passes; one sample stroke has to show them.
    sample.opacity = sample.opacity.max(0.6);
    sample.dynamics.flow = sample.dynamics.flow.max(0.35);

    let mut canvas = PaintingPipeline::new(width, height);
    canvas.set_color([1.0; 4]);
    canvas.set_brush(sample);
    canvas.begin_stroke(0, 1, 0);
    let margin = diameter * 0.55;
    for step in 0..=STEPS {
        let t = step as f32 / STEPS as f32;
        let x = margin + (w - 2.0 * margin) * t;
        let y = h * 0.5 - (t * std::f32::consts::TAU).sin() * h * 0.16;
        let pressure = (t * std::f32::consts::PI).sin().powf(0.6).max(0.12);
        canvas.stroke_to(x, y, pressure);
    }
    canvas.end_stroke();
    let layer = canvas.layers.active_layer();
    let pixel = |i: u32| {
        layer
            .and_then(|l| l.surface.surface().get_pixel(i % width, i / width))
            .map_or(0.0, |p| p[3])
    };
    (0..width * height)
        .map(|i| (pixel(i).clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::builtin_presets;

    #[test]
    fn every_built_in_brush_shows_a_stroke_inside_its_frame() {
        let (width, height) = (120u32, 30u32);
        let mut seen = Vec::new();
        for brush in builtin_presets() {
            let sample = stroke_preview(&brush, width, height);
            assert_eq!(sample.len(), (width * height) as usize);
            let strongest = *sample.iter().max().unwrap();
            assert!(strongest > 90, "{} shows only {strongest}", brush.name);
            let ink = sample.iter().filter(|c| **c > 40).count();
            assert!(
                (100..3000).contains(&ink),
                "{} covers {ink} pixels",
                brush.name
            );
            let above_middle = sample[..(width * 8) as usize].iter().any(|c| *c > 20);
            assert!(above_middle, "{} does not follow the curve", brush.name);
            assert!(!seen.contains(&sample), "{} looks like another", brush.name);
            seen.push(sample);
        }
    }
}
