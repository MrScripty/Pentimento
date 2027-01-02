//! The selected object's own material, below whatever is painted on it.
use super::Object;
use crate::{
    asks::{Asks, SurfaceEdit},
    egui::{self, Ui},
    state::EguiUiSnapshot,
    widgets::{Dropdown, Entry, Section, Slider, Swatch, Tip, check, hint, wide_button},
};
use pentimento_frontend_core::{
    material_graph::{Catalog, MaterialGraph},
    numbers::Range,
};
use pentimento_ipc::{
    Hair, LiveLayerCommand, LookCommand, LookState, ObjectMaterial, Optics, Smoke,
};

pub(crate) fn show(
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
        smoke(ui, &mut next, &shown.material);
        if shown.material.optics.smoke.is_none() {
            hair(ui, &mut next.optics);
        }
        bar(ui, &mut next.opacity, "Opacity", "");
        let about = "A clear layer like varnish or car paint";
        bar(ui, &mut next.clearcoat, "Coat", about);
        if shown.material.clearcoat > 0.0 {
            bar(ui, &mut next.clearcoat_roughness, "Coat roughness", "");
        }
        optics(ui, &mut next.optics, &shown.material.optics);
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

/// Smoke in the shape of the object. What is seen of its surface in the viewport only tells
/// where it is.
fn smoke(ui: &mut Ui, next: &mut ObjectMaterial, shown: &ObjectMaterial) {
    let on = shown.optics.smoke.is_some();
    let about = "Fills the object with smoke, a cloud or fire in place of its surface. Color and \
                 glow are those of the smoke. Shown in traced pictures.";
    if let Some(on) = check(ui, "Smoke", on, about) {
        next.optics.smoke = on.then(Smoke::default);
        next.opacity = if on { 0.25 } else { 1.0 };
    }
    let Some(now) = &mut next.optics.smoke else {
        return;
    };
    let bar = |ui: &mut Ui, value: &mut f32, range: Range, label: &str, hint: &str| {
        let asked = Slider::new(label, *value, range).hint(hint).show(ui);
        *value = asked.unwrap_or(*value);
    };
    let share = Range::new(0.0, 1.0, 0.01);
    let about = "How often light meets a particle within a metre. Fog has less than 0.1, a small \
                 cloud 10 and more.";
    let range = Range::new(0.0, Smoke::MOST_THICKNESS, 0.01).power(5.0);
    bar(ui, &mut now.thickness, range, "Thickness", about);
    let about = "How deep the valleys between billows are. Without any, smoke fills the object.";
    bar(ui, &mut now.uneven, share, "Billows", about);
    if now.uneven > 0.0 {
        let [low, high] = Smoke::SIZES;
        let range = Range::new(low, high, 0.01).power(2.0);
        let about = "Of the largest ones, as a share of the object";
        bar(ui, &mut now.size, range, "Billow size", about);
    }
    let about = "How gradually the smoke begins at the surface";
    bar(ui, &mut now.softness, share, "Soft edges", about);
    let about = "Where light goes: 1 straight on, as in clouds, 0 anywhere, -1 back";
    let range = Range::new(-Smoke::MOST_FORWARD, Smoke::MOST_FORWARD, 0.01);
    bar(ui, &mut now.forward, range, "Direction", about);
    let mut detail = now.detail as f32;
    let [low, high] = Smoke::DETAILS.map(|v| v as f32);
    let about = "Cells along the longest side. More show finer billows and take longer.";
    bar(
        ui,
        &mut detail,
        Range::new(low, high, 8.0),
        "Smoke detail",
        about,
    );
    now.detail = detail as u32;
    if wide_button(ui, true, egui::Button::new("Other billows")).clicked() {
        now.seed = now.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) >> 1;
    }
}

/// Hair that grows on the object. The viewport only shows the object.
fn hair(ui: &mut Ui, next: &mut Optics) {
    let about = "Lets hair, fur or grass grow on the object, in the colors that its surface has \
                 there. Shown in traced pictures.";
    if let Some(on) = check(ui, "Hair", next.hair.is_some(), about) {
        next.hair = on.then(Hair::default);
        return;
    }
    let Some(now) = &mut next.hair else {
        return;
    };
    let bar = |ui: &mut Ui, value: &mut f32, range: Range, label: &str, hint: &str| {
        let asked = Slider::new(label, *value, range).hint(hint).show(ui);
        *value = asked.unwrap_or(*value);
    };
    let share = Range::new(0.0, 1.0, 0.01);
    let mut count = now.count as f32;
    let range = Range::new(1.0, Hair::MOST as f32, 1.0).power(4.0);
    let about = "How many there are on the whole object";
    bar(ui, &mut count, range, "Strands", about);
    now.count = count as u32;
    let [low, high] = Hair::LENGTHS;
    let range = Range::new(low, high, 0.001).power(3.0);
    let about = "As a share of the longest side of the object";
    bar(ui, &mut now.length, range, "Hair length", about);
    let [low, high] = Hair::THICKNESSES;
    let range = Range::new(low, high, 0.01).power(4.0);
    let about = "At the root, in millimetres. Human hair has 0.07.";
    bar(ui, &mut now.thickness, range, "Hair thickness", about);
    bar(ui, &mut now.droop, share, "Droop", "How far it hangs down");
    bar(ui, &mut now.curl, share, "Curls", "");
    let about = "How much of it comes together in tufts";
    bar(ui, &mut now.clump, share, "Tufts", about);
    let about = "How much lengths and directions differ";
    bar(ui, &mut now.uneven, share, "Unruly", about);
    let about = "Smooth hair has narrow, bright highlights";
    bar(ui, &mut now.roughness, share, "Hair roughness", about);
    if wide_button(ui, true, egui::Button::new("Other hair")).clicked() {
        now.seed = now.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) >> 1;
    }
}

/// Brushed metal, films and glass, which the path tracer shows.
fn optics(ui: &mut Ui, next: &mut Optics, shown: &Optics) {
    let bar = |ui: &mut Ui, value: &mut f32, range: Range, label: &str, hint: &str| {
        let asked = Slider::new(label, *value, range).hint(hint).show(ui);
        *value = asked.unwrap_or(*value);
    };
    let about = "Draws highlights out in one direction, as on brushed metal and hair. \
                 Shown in traced pictures.";
    let share = Range::new(0.0, 1.0, 0.01);
    bar(ui, &mut next.stretch, share, "Brushed", about);
    if shown.stretch > 0.0 {
        let about = "Turns the direction of the highlights. At 0 they follow the texture from \
                     left to right.";
        let angle = Range::new(-180.0, 180.0, 1.0);
        bar(ui, &mut next.stretch_angle, angle, "Brush angle (°)", about);
    }
    let about = "A film as thin as light waves, like oil on water or a soap bubble. 200 to 600 nm \
                 give the strongest colors. Shown in traced pictures.";
    let thickness = Range::new(0.0, 2000.0, 5.0).power(2.0);
    bar(ui, &mut next.film, thickness, "Thin film (nm)", about);
    if shown.film > 0.0 {
        let about = "How much the film bends light. Water has 1.33, oil 1.5.";
        bar(
            ui,
            &mut next.film_ior,
            Range::new(1.0, 2.5, 0.01),
            "Film index",
            about,
        );
    }
    let about = "How much glass bends light. Water has 1.33, window glass 1.5, diamond 2.42.";
    bar(
        ui,
        &mut next.ior,
        Range::new(1.0, 3.0, 0.01),
        "Glass index",
        about,
    );
    let about = "How far glass spreads white light into colors. Window glass has 0.3, flint \
                 glass 0.7. Shown in traced pictures.";
    bar(
        ui,
        &mut next.dispersion,
        Range::new(0.0, 2.0, 0.01),
        "Rainbow",
        about,
    );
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
    catalog.from_material(kind, now)
}
