# crates/egui-ui/src/object

## Purpose
The dock of object mode: the selected material, lights, surroundings, water and haze,
camera and presentation.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | The order of the sections, and the turntable that is set before it runs. |
| `material.rs` | Material of the one selected object. |
| `lights.rs` | List of lights, and all settings of the selected one. |
| `surroundings.rs` | Sky, studio light or a panorama, and the ground. |
| `medium.rs` | Water or air between the camera and the objects. |
| `camera.rs` | Exposure, lens, focus, shaded corners, turntable and saving a picture. |

## Problem
The look of a scene is one report with many settings that depend on each other.

## Constraints
- Only settings that have an effect are shown.
- Several interfaces and the scene itself may change the look at any time.

## Decision
Each section copies its part of `LookState`, lets the controls change the copy, and
sends it whole when it differs. Units, words and ranges come from
`frontend_core::look`.

## Alternatives Rejected
- A command for each field: the contract has whole parts, which also keeps related values together.

## Invariants
- A copy starts from the accepted state in each frame, so nothing old is sent back.
- Setting a control to the value it has sends nothing.

## Revisit Triggers
- Settings are changed for several objects at once.

## Dependencies
**Internal:** `widgets/`, `file_dialog.rs`, `pentimento-ipc`, `pentimento-frontend-core`
**External:** `egui`

## Related ADRs
None.
