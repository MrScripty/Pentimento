# crates/egui-ui/src/tests

## Purpose
Tests of the whole workspace through real frames of egui.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | A window without a screen: pointer, keys, and controls found by name. |
| `shell.rs` | Startup, modes, panels, menus, messages and the keyboard. |
| `files.rs` | Dialogs for files. |
| `object.rs`, `paint.rs`, `layers.rs`, `graph.rs`, `height.rs`, `sculpt.rs`, `modeling.rs`, `render.rs` | One for each section. |
| `widgets.rs` | What all controls share. |
| `pictures.rs` | Pictures of each mode, on request. |

## Problem
Most mistakes in an immediate interface are in how input, focus and layers of the
window meet, which tests of single functions do not show.

## Constraints
- No window, graphics card or renderer.
- Times are not asserted, because the machine is shared.

## Decision
Controls are found in the tree that AccessKit gets, so a control without a name cannot
be tested and fails. Commands are compared as the renderer would receive them.
`PENTIMENTO_EGUI_TIMES=1` with `--nocapture` prints the time of a frame with a large
graph.

## Alternatives Rejected
- Finding controls by their drawn text: icons have none, and text may be cut off.

## Invariants
- The state changes only through reports, as in the application.

## Revisit Triggers
- `egui_kittest` becomes a dependency.

## Dependencies
**Internal:** `test_render.rs`, `tests/ui/fixtures/material-catalog.json`
**External:** `egui`, `serde_json`

## Related ADRs
None.
