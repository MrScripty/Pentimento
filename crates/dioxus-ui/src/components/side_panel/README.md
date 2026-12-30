# crates/dioxus-ui/src/components/side_panel

## Purpose
The sections of the side panel in Object mode. `../side_panel.rs` puts them in order.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `material.rs` | Material of the one selected object, as values or as nodes. |
| `lights.rs` | List of lights, and light, pattern and shadows of the selected one. |
| `environment.rs` | Surroundings, sky, and water or air before the camera. |
| `camera.rs` | Lens, exposure and focus, and how the scene is presented. |

## Problem
The look of a scene is one report with many settings that depend on each other.

## Constraints
- Several interfaces and the scene itself may change the look at any time.

## Decision
Each section gets its part of the renderer's last report, and sends that part whole as a
`LookCommand` when a control changes it.

## Alternatives Rejected
- A copy of the look in the panel: it would send back what others have changed since.

## Invariants
- All values come from the last report of the renderer.
- Focal length is only a unit for display. The camera is set by its angle.

## Revisit Triggers
- Settings are changed for several objects at once.

## Dependencies
**Internal:** `components/panel.rs`, `components/slider.rs`, `pentimento-frontend-core`, `pentimento-ipc`
**External:** Dioxus

## Related ADRs
- `ADR-001` active frontends and contract ownership.
