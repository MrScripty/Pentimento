//! Work on the whole layer: fills, adjustments, texture size and export.
use crate::{
    controls::{button, choose, paint, paint_layer, percent, pick, slider, wide_slider},
    egui,
    state::EguiUiRuntime,
};
use pentimento_frontend_core::NativePaintState;
use pentimento_ipc::{
    PAINT_TEXTURE_SIZES, PaintCommand, PaintFilter, PaintOperation, SurfaceMaskKind,
    SurfaceMaskSettings, UiToBevy,
};

/// What the user is preparing; the renderer hears of it when it is applied.
#[derive(Debug, Clone)]
pub(crate) struct Draft {
    filter: PaintFilter,
    shape: SurfaceMaskSettings,
    /// Mask the layer with the shape instead of painting its color.
    mask: bool,
    folder: String,
}
impl Default for Draft {
    fn default() -> Self {
        Self {
            filter: FILTERS[0].0,
            shape: SurfaceMaskSettings::default(),
            mask: false,
            folder: String::new(),
        }
    }
}

/// Adjustments with the values they start from.
const FILTERS: [(PaintFilter, &str); 8] = [
    (
        PaintFilter::Levels {
            black: 0.0,
            white: 1.0,
            gamma: 1.0,
        },
        "Levels",
    ),
    (
        PaintFilter::BrightnessContrast {
            brightness: 0.0,
            contrast: 0.0,
        },
        "Brightness and contrast",
    ),
    (
        PaintFilter::HueSaturation {
            hue: 0.0,
            saturation: 0.0,
            lightness: 0.0,
        },
        "Hue and saturation",
    ),
    (PaintFilter::Blur { radius: 4.0 }, "Blur"),
    (
        PaintFilter::Sharpen {
            amount: 1.0,
            radius: 2.0,
        },
        "Sharpen",
    ),
    (
        PaintFilter::Noise {
            amount: 0.2,
            size: 1.0,
        },
        "Add noise",
    ),
    (PaintFilter::Posterize { steps: 6 }, "Posterize"),
    (PaintFilter::Invert, "Invert"),
];

pub(crate) fn show(
    ui: &mut egui::Ui,
    state: &NativePaintState,
    runtime: &mut EguiUiRuntime,
    commands: &mut Vec<UiToBevy>,
) {
    let draft = &mut runtime.paint_operation;
    ui.horizontal_wrapped(|ui| {
        if ui.button("Fill layer").clicked() {
            paint_layer(commands, PaintOperation::FillLayer);
        }
        if ui.button("Clear layer").clicked() {
            paint_layer(commands, PaintOperation::Clear);
        }
    });
    adjustments(ui, &mut draft.filter, commands);
    if state.on_object() {
        ui.separator();
        shape(ui, draft, commands);
        ui.separator();
        texture(ui, state, commands);
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut draft.folder)
                .desired_width((ui.available_width() - 105.0).max(60.0))
                .hint_text("Folder for PNG files"),
        );
        let folder = draft.folder.trim();
        if button(ui, !folder.is_empty(), "Export images") {
            let folder = folder.into();
            paint(commands, PaintCommand::ExportImages { folder });
        }
    });
}

fn adjustments(ui: &mut egui::Ui, filter: &mut PaintFilter, commands: &mut Vec<UiToBevy>) {
    let kind = |f: &PaintFilter| std::mem::discriminant(f);
    let current = FILTERS.iter().position(|(f, _)| kind(f) == kind(filter));
    let names = FILTERS.iter().enumerate().map(|(i, (_, name))| (i, *name));
    if let Some(index) = choose(ui, "Adjust", current.unwrap_or(0), names) {
        *filter = FILTERS[index].0;
    }
    let share = |ui: &mut egui::Ui, value: &mut f32, range, label: &str| {
        if let Some(edited) = percent(ui, *value, range, label) {
            *value = edited;
        }
    };
    let wide = |ui: &mut egui::Ui, value: &mut f32, range, label: &str| {
        if let Some(edited) = wide_slider(ui, *value, range, label) {
            *value = edited;
        }
    };
    match filter {
        PaintFilter::Invert => {}
        PaintFilter::Levels {
            black,
            white,
            gamma,
        } => {
            share(ui, black, 0.0..=99.0, "Black point");
            wide(ui, gamma, 0.1..=10.0, "Midtones");
            share(ui, white, 1.0..=100.0, "White point");
        }
        PaintFilter::BrightnessContrast {
            brightness,
            contrast,
        } => {
            share(ui, brightness, -100.0..=100.0, "Brightness");
            share(ui, contrast, -100.0..=100.0, "Contrast");
        }
        PaintFilter::HueSaturation {
            hue,
            saturation,
            lightness,
        } => {
            if let Some(edited) = slider(ui, *hue, -180.0..=180.0, "Hue °") {
                *hue = edited;
            }
            share(ui, saturation, -100.0..=100.0, "Saturation");
            share(ui, lightness, -100.0..=100.0, "Lightness");
        }
        PaintFilter::Blur { radius } => wide(ui, radius, 0.5..=256.0, "Radius (px)"),
        PaintFilter::Sharpen { amount, radius } => {
            share(ui, amount, 0.0..=500.0, "Amount");
            wide(ui, radius, 0.5..=64.0, "Radius (px)");
        }
        PaintFilter::Noise { amount, size } => {
            share(ui, amount, 0.0..=100.0, "Amount");
            wide(ui, size, 1.0..=128.0, "Grain size (px)");
        }
        PaintFilter::Posterize { steps } => {
            ui.add(egui::Slider::new(steps, 2..=64).text("Steps"));
        }
    }
    if ui.button("Apply adjustment").clicked() {
        paint_layer(commands, PaintOperation::Filter { filter: *filter });
    }
}

fn shape(ui: &mut egui::Ui, draft: &mut Draft, commands: &mut Vec<UiToBevy>) {
    let shape = &mut draft.shape;
    let kinds = SurfaceMaskKind::ALL.map(|kind| (kind, kind.label()));
    if let Some(kind) = choose(ui, "Follow the shape", shape.kind, kinds) {
        shape.kind = kind;
    }
    let size = if shape.kind == SurfaceMaskKind::Noise {
        "Patch size (cm)"
    } else {
        "Reach (cm)"
    };
    if let Some(edited) = wide_slider(ui, shape.size, 0.1..=200.0, size) {
        shape.size = edited;
    }
    for (value, label) in [
        (&mut shape.amount, "Amount"),
        (&mut shape.contrast, "Contrast"),
        (&mut shape.breakup, "Breakup"),
    ] {
        if let Some(edited) = percent(ui, *value, 0.0..=100.0, label) {
            *value = edited;
        }
    }
    ui.checkbox(&mut shape.invert, "Everywhere else instead");
    ui.horizontal(|ui| {
        let uses = [(false, "Paint the color"), (true, "Mask the layer")];
        if let Some(mask) = pick(ui, draft.mask, uses) {
            draft.mask = mask;
        }
        if ui.button("Apply shape").clicked() {
            let mask = draft.shape;
            let operation = if draft.mask {
                PaintOperation::MaskSurface { mask }
            } else {
                PaintOperation::FillSurface { mask }
            };
            paint_layer(commands, operation);
        }
    });
}

fn texture(ui: &mut egui::Ui, state: &NativePaintState, commands: &mut Vec<UiToBevy>) {
    let layers = state.target.uv_layers.as_ref().filter(|l| l.enabled);
    let current = layers.map_or(0, |l| l.size[0]);
    ui.label("Texture size (cannot be undone)");
    ui.add_enabled_ui(layers.is_some(), |ui| {
        ui.horizontal(|ui| {
            for size in PAINT_TEXTURE_SIZES {
                let chosen = ui.selectable_label(size == current, size.to_string());
                if chosen.clicked() && size != current {
                    paint_layer(commands, PaintOperation::Resize { size });
                }
            }
        });
    });
}
