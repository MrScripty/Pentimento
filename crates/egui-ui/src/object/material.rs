//! The selected object's own material, below whatever is painted on it.
use super::Object;
use crate::{
    asks::{Asks, SurfaceEdit},
    egui::{self, Ui},
    state::EguiUiSnapshot,
    widgets::{Dropdown, Entry, Section, Slider, Swatch, Tip, check, hint, wide_button},
};
use pentimento_frontend_core::{
    colors,
    material_graph::{Catalog, MaterialGraph, ParamValue, Values},
    numbers::Range,
};
use pentimento_ipc::{LiveLayerCommand, LookCommand, LookState, ObjectMaterial};

pub(super) fn show(
    ui: &mut Ui,
    state: &EguiUiSnapshot,
    look: &LookState,
    object: &mut Object,
    asks: &mut Asks,
) {
    // Which nodes there are is told once, when they can be of use.
    let wanted = look.material.is_some() && state.live.catalog.is_none();
    if wanted && !std::mem::replace(&mut object.asked_nodes, true) {
        asks.live_layer(LiveLayerCommand::ShowMaterials);
    }
    let name = look.material.as_ref().map_or("", |m| &m.name);
    Section::new("Material").note(name).show(ui, |ui| {
        let Some(shown) = &look.material else {
            let several = look.selected > 1;
            return hint(
                ui,
                if several {
                    "Select a single object to change its material."
                } else {
                    "Select an object to change its material."
                },
            );
        };
        let mut next = shown.material.clone();
        let share = Range::new(0.0, 1.0, 0.01);
        let bar = |ui: &mut Ui, value: &mut f32, label: &str, hint: &str| {
            let asked = Slider::new(label, *value, share).hint(hint).show(ui);
            *value = asked.unwrap_or(*value);
        };
        if shown.surface.is_some() {
            nodes(ui, state, asks);
        } else {
            if let Some(color) = Swatch::new("Color", next.color).show(ui) {
                next.color = color;
            }
            bar(ui, &mut next.metallic, "Metallic", "");
            bar(ui, &mut next.roughness, "Roughness", "");
            let about = "Strength of reflections on what is not metal. Most things have 0.5.";
            bar(ui, &mut next.reflectance, "Reflections", about);
            let first = state.live.catalog.as_deref();
            if let Some(graph) = first.and_then(|c| begin(ui, c, &shown.material)) {
                asks.surface(SurfaceEdit::Start(graph));
            }
        }
        bar(ui, &mut next.opacity, "Opacity", "");
        let about = "A clear layer like varnish or car paint";
        bar(ui, &mut next.clearcoat, "Coat", about);
        if shown.material.clearcoat > 0.0 {
            bar(ui, &mut next.clearcoat_roughness, "Coat roughness", "");
        }
        let glow = Range::new(0.0, 1000.0, 0.1).power(4.0);
        let glow = Slider::new("Glow", next.emissive_strength, glow)
            .hint("Light the object gives off. 1 is white on the screen; more blooms.");
        next.emissive_strength = glow.show(ui).unwrap_or(next.emissive_strength);
        if shown.material.emissive_strength > 0.0
            && let Some(color) = Swatch::new("Glow color", next.emissive).show(ui)
        {
            next.emissive = color;
        }
        if let Some(on) = check(ui, "Visible from both sides", next.double_sided, "") {
            next.double_sided = on;
        }
        if next != shown.material {
            asks.look(LookCommand::SetMaterial(next));
        }
    });
}

/// What an object has whose material is made of nodes.
fn nodes(ui: &mut Ui, state: &EguiUiSnapshot, asks: &mut Asks) {
    hint(ui, "Color, roughness and reflections come from nodes.");
    let open = state.surface.shown().is_some();
    let edit = egui::Button::new("Edit the nodes").selected(open);
    if wide_button(ui, state.live.catalog.is_some(), edit).clicked() {
        asks.surface(if open {
            SurfaceEdit::Close
        } else {
            SurfaceEdit::Open
        });
    }
    let remove = "Remove the nodes";
    let response = wide_button(ui, true, egui::Button::new(remove));
    let about = "The color, roughness and reflections stay. Light no longer enters the object.";
    Tip::new(remove).hint(about).on(&response);
    if response.clicked() {
        asks.surface(SurfaceEdit::Remove);
    }
}

/// Offers the first node of a material without any. It has the looks of the object.
fn begin(ui: &mut Ui, catalog: &Catalog, now: &ObjectMaterial) -> Option<MaterialGraph> {
    let kinds: Vec<_> = catalog
        .surfaces()
        .map(|n| Entry::new(&*n.kind, &*n.label))
        .collect();
    if kinds.is_empty() {
        return None;
    }
    let kind = Dropdown::actions("Make it of nodes").show(ui, None, &kinds)?;
    let values = Values::from([
        (
            "color".into(),
            ParamValue::Triple(colors::to_linear(now.color)),
        ),
        ("roughness".into(), ParamValue::Number(now.roughness)),
        ("metallic".into(), ParamValue::Number(now.metallic)),
        ("reflections".into(), ParamValue::Number(now.reflectance)),
    ]);
    catalog.surface_graph(kind, &values)
}
