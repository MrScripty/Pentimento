# crates/egui-ui/src

## Purpose
Pentimento’s primary editor and an embeddable workspace for Rust applications
that own an egui context. The standalone example runs without Bevy.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `lib.rs` | Public facade for the egui UI crate and its exported state types. |
| `app.rs` | Arrangement of the window, keyboard ownership, and the areas that strokes keep off. |
| `state.rs` | Local UI state, ordered input batches and the renderer’s reported state. |
| `asks.rs` | Collects the commands of one frame. |
| `toolbar.rs`, `add_menu.rs`, `file_dialog.rs`, `notices.rs` | Menus and modes, adding objects, all file work, errors and notices. |
| `object/`, `paint/`, `sculpt/`, `modeling/` | One mode each. |
| `graph/` | Editor for the graphs of materials and masks. |
| `render.rs`, `render/` | The Render page: the traced view, its tools, snapshots and cameras, and the look of the scene from the sections in `object/`. |
| `height.rs` | Showing and baking painted height, in three docks. |
| `brushes.rs` | The brush shelf that painting and sculpting share. |
| `widgets/`, `theme.rs`, `icons.rs`, `pictures.rs` | Controls, colors, icons, and pictures on the graphics card. |
| `tests/` | The workspace driven by real input. |
| `test_render.rs` | Test-only CPU capture of actual egui triangles, clipping and font-atlas output. |

## Problem
Pentimento needs an egui implementation path that can mirror the existing native
frontend surface without pushing egui-specific layout code into the Bevy app
composition root.

## Constraints
- Must consume the shared `crates/ipc` contract instead of inventing a separate
  native-only vocabulary.
- Must remain presentation-focused; Bevy resource ownership and startup/resize
  lifecycles stay in `crates/app`.
- Other hosts must be able to reuse the workspace and route input without
  depending on Bevy or Pentimento’s desktop event loop.

## Decision
Keep the egui widget tree and UI-local runtime state in a dedicated crate that
exports a small public facade to the Bevy adapter layer, while shared
backend-derived native frontend state lives in `crates/frontend-core`.

## Alternatives Rejected
- Embedding egui directly in `crates/app`: rejected because it would mix
  immediate-mode widget code into application orchestration.
- Reusing the Dioxus crate for egui rendering: rejected because the framework
  runtime and rendering model are different enough to require separate
  presentation code.

## Invariants
- `crates/ipc` remains the only typed contract used for backend communication.
- This crate owns presentation and UI-local state only, not Bevy startup or
  scene mutation lifecycles.

## Revisit Triggers
- A mode needs state that outlives a project.
- Dioxus gets the same sections, and more of them can be shared.

## Dependencies
**Internal:** `crates/ipc`, `crates/frontend-core`  
**External:** `egui` (the same version as `bevy_egui` uses in the Bevy adapter)

## Related ADRs
- `ADR-001` active frontends and contract ownership.

## Usage Examples
```rust
use pentimento_egui_ui::egui;
use pentimento_egui_ui::{EguiUiRuntime, EguiUiSnapshot, show_root_ui};

let mut runtime = EguiUiRuntime::default();
let mut snapshot = EguiUiSnapshot::default();
let _commands = show_root_ui(&egui::Context::default(), &mut snapshot, &mut runtime);
```

## API Consumer Contract
- Consumers provide the current backend snapshot and a mutable runtime state.
- The root UI returns typed `UiToBevy` commands for the host to dispatch.
- The host owns command timing and scene/resource side effects. It applies backend
  receipts before drawing and dispatches returned commands through the shared owner.
- Brush settings, selection, history availability, projection status and document
  ownership come from acknowledged snapshots. Editing controls send commands;
  they do not optimistically change accepted settings. Graphs and masks of live
  layers show an edit at once, as `frontend_core::live_layers` describes.
- `runtime.ui_regions()` supplies real panel/window/menu/picker rectangles in egui
  points. The native adapter converts by `pixels_per_point / window_scale_factor`
  and publishes `LayoutUpdate`; an open document modal includes the whole viewport.
- New freezes the exact decimal generation on confirmation creation. Pending
  operations suppress duplicate submission and cancellation; only a newer matching
  operation receipt closes the modal. The shared native reducer retains exactly
  three latest operation receipts so a different operation cannot hide completion.
- A name is typed in the place where it is shown and sent with Enter. What is typed
  but not sent is forgotten when the project or the mode changes.
- Keys belong to the scene until a control asks for them: typing in a field, a menu,
  the canvas of a graph, or F6, which brings the keyboard to the controls. Tab then goes
  on, and Escape gives the keyboard back.
- UV history counters describe retained/pending payload, not total process memory.
  Backend notices expose expiration, admission refusal and external-edit conflicts.
  Sculpt Undo/Redo restores committed strokes through the existing validated owner;
  these controls do not add nondestructive sculpt deformation layers.

## Native Workspace

Every mode has a dock at the right; Paint, Sculpt and Edit mesh add a tool strip at the
left and an options bar along the top. Tools, tips and blend modes come from the
renderer's catalog. See [workspace design and evidence](../WORKSPACE.md).

## Validation
`cargo test -p pentimento-egui-ui --lib` exercises real egui widgets without the
Bevy renderer. Production native-controller tests in
`crates/app/src/input/direct_uv_native_tests.rs` also drive egui widgets through
shared commands into CPU paint assets and input arbitration. Those headless checks
are separate from native GUI, GPU and stylus qualification. Dependency migration
and the egui version coupling remain a separate workstream.

## Structured Producer Contract
- Produces in-process `UiToBevy` command values only.
- Command shapes and enum variants must remain aligned with `crates/ipc`.
- No persisted artifact or stable external serialization is produced here.

## Native Input Contract
How keys and presses reach the scene in order is described once, in
[the adapter's README](../../app/src/render/ui_egui/README.md#native-input-contract).
