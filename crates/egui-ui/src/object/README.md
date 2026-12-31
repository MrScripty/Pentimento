# crates/egui-ui/src/object

## Purpose
The Object dock lets artists arrange and animate objects, edit materials and
lights, set up the environment and use the camera.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | The sections of Object mode, and the turntable that is set before it runs. Lights in full, surroundings, haze and camera stand on the Render page. |
| `browser.rs` | Search, selection and visibility, with a virtualized list and a local transform draft. |
| `timeline.rs`, `timeline/` | Rig and shape keys, clip selection, key timing, playback and the frame export dialog for the selected object. |
| `material.rs` | Material of the one selected object. |
| `lights.rs` | List of lights, and all settings of the selected one. |
| `surroundings.rs` | Sky, studio light or a panorama, and the ground. |
| `medium.rs` | Water or air between the camera and the objects. |
| `camera.rs` | Exposure, lens, focus, shaded corners and the turntable. |

## Problem
The look of a scene is one report with many settings that depend on each other.

## Constraints
- Only settings that have an effect are shown.
- Several interfaces and the scene itself may change the look at any time.

## Decision
Each lighting section copies its part of `LookState`, lets the controls change the copy, and
sends it whole when it differs. Units, words and ranges come from
`frontend_core::look`.

Opening Objects subscribes to scene changes. Closing it releases the list.
The search index changes only when names, IDs or the query change.
A draft belongs to the selected object in one document generation. Scene
updates replace the draft when its original transform changes. Apply sends
one command for the engine to validate and record in history.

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
