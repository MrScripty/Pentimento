//! Trying a rebuild on the object. It follows the settings until it is applied.
use crate::{
    asks::Asks,
    egui::Ui,
    widgets::{action_grid, check, hint, notice},
};
use pentimento_ipc::{
    SculptCommand, SculptMeshInfo, SculptPreviewCommand, SculptPreviewInfo, SculptPreviewStage,
    SculptRebuild,
};

/// The preview of rebuilds of one kind, if it is on.
pub(super) fn of(mesh: Option<&SculptMeshInfo>, reduces: bool) -> Option<&SculptPreviewInfo> {
    let preview = mesh.and_then(|mesh| mesh.preview.as_ref());
    preview.filter(|preview| preview.reduces == reduces)
}

/// The controls of a preview. `asked` holds what was sent last.
pub(super) fn show(
    ui: &mut Ui,
    preview: Option<&SculptPreviewInfo>,
    rebuild: SculptRebuild,
    asked: &mut Option<SculptRebuild>,
    asks: &mut Asks,
) {
    let mut ask = |command| asks.sculpt(SculptCommand::Preview { command });
    let applying = preview.is_some_and(|p| p.stage == SculptPreviewStage::Applying);
    let about = "Shows the new faces on the object while you change settings or draw guides. Every change starts from the same original, so its shape does not wear down.";
    let switched = ui.add_enabled_ui(!applying, |ui| {
        ui.push_id(matches!(rebuild, SculptRebuild::Reduce { .. }), |ui| {
            check(ui, "Live preview", preview.is_some(), about)
        })
        .inner
    });
    let enabled = switched.inner;
    let changed = preview.is_some() && !applying && *asked != Some(rebuild);
    if enabled == Some(true) || enabled.is_none() && changed {
        *asked = Some(rebuild);
        ask(SculptPreviewCommand::Show { rebuild });
    }
    if enabled == Some(false) {
        ask(SculptPreviewCommand::Cancel);
    }
    let Some(preview) = preview else { return };
    let text = match preview.stage {
        SculptPreviewStage::Preparing => "Preparing the object…",
        SculptPreviewStage::Refining => "Working out the faces…",
        SculptPreviewStage::Ready => preview.text.as_deref().unwrap_or_default(),
        SculptPreviewStage::Applying => "Applying…",
    };
    notice(ui, text);
    let base = match preview.again {
        true => "Made from the shape before the last rebuild, which this replaces.",
        false => "Made from the object as it is. It changes only when you apply this.",
    };
    hint(ui, base);
    let buttons = [
        ("Apply this result", !applying),
        ("Back to the original", true),
    ];
    match action_grid(ui, 2, &buttons) {
        Some(0) => ask(SculptPreviewCommand::Apply),
        Some(_) => ask(SculptPreviewCommand::Cancel),
        None => {}
    }
}
