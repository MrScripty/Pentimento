//! Object mode. All properties come from the current renderer snapshot.
mod camera;
mod environment;
mod lights;
mod material;

use super::{height::PaintedHeight, timeline::Timeline};
use crate::bridge::DioxusBridge;
use dioxus::prelude::*;
use pentimento_ipc::{LookCommand, UiToBevy};

const STYLE: &str = r#"
.object-dock {
    display: flex;
    flex-direction: column;
    width: min(304px,60%);
    flex-shrink: 0;
    background: #303030;
    overflow-y: auto;
    min-height: 0;
    pointer-events: auto;
    position: relative;
    z-index: 10;
    font-size: 13px;
}
.object-dock > * { flex-shrink: 0; }
.dock-notice { background: #232323; color: #e2e2e2; padding: 10px; }

"#;

#[component]
pub fn SidePanel(bridge: DioxusBridge) -> Element {
    let state = bridge.read();
    let sender = bridge.clone();
    let send =
        use_callback(move |command: LookCommand| sender.send(UiToBevy::LookCommand(command)));
    let height = bridge.clone();
    let ready = state.project.available && !state.project.active;
    rsx! {
        style { {STYLE} }
        aside { class:"object-dock panel", aria_label:"Object properties",
            if let Some(look) = &state.look {
                material::Material { material:look.material.clone(), multiple:look.selected > 1, bridge:bridge.clone(), send }
            }
            if let Some(info) = state.painted_height.as_ref().filter(|h| h.painted) {
                PaintedHeight { key:"{info.object}", object:info.clone(), send: move |command| height.send(UiToBevy::PaintedHeight(command)) }
            }
            if let Some(timeline) = &state.timeline {
                Timeline { key:"{timeline.object}", bridge:bridge.clone(), state:timeline.clone() }
            }
            if let Some(look) = state.look.clone() {
                lights::Lights { lights:look.lights, patterns:look.light_patterns, ready, bridge:bridge.clone(), send }
                environment::Environment { surroundings:look.surroundings, sky:look.sky, panorama:look.panorama,
                    ground:look.ground, ready, bridge:bridge.clone(), send }
                environment::Water { medium:look.medium, send }
                camera::Camera { view:look.view, picking:look.picking_focus, ao:look.ambient_occlusion, bounce:look.bounce, status:look.bounce_status, bridge:bridge.clone(), send }
                camera::Present { bridge:bridge.clone(), table:look.turntable, output:look.render, ready, busy:look.busy, send }
            } else {
                p { class:"dock-notice", role:"status", "Waiting for the renderer." }
            }
        }
    }
}
