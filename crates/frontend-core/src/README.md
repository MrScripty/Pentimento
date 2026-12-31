# crates/frontend-core/src

## Purpose
This directory contains shared frontend abstractions that multiple Pentimento
frontend implementations depend on at runtime.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `lib.rs` | Public facade for shared frontend abstractions and contracts. |
| `cef_keyboard.rs` | Framework-independent Linux CEF virtual-key and UTF-16 text encoding. |
| `native_state.rs` | Shared native frontend snapshot state and backend message application helpers. |
| `objects.rs` | Object list updates, selection and commands scoped to one open project. |
| `layers.rs` | One layer list and its commands for canvases and objects. |
| `live_layers.rs` | Layers that fill themselves: edits that show at once, their numbers, and the graph being edited. |
| `object_surface.rs` | The nodes of the selected object's own material, edited the same way. |
| `material_graph.rs`, `material_graph/` | Documents of material graphs and mask stacks with every edit of them, and the catalog of nodes, masks and settings that the renderer sends. |
| `graph_layout.rs` | Sizes of nodes, places of sockets, link curves, and panning and zooming of a graph. |
| `files.rs`, `file_dialog.rs` | File options and commands, chooser responses, frame ranges and completion receipts. |
| `timeline.rs` | Selection of animation channels and local drafts for keys, joints and shape edits. |
| `painted_height.rs` | Ways to show painted height, and the details that baking offers. |
| `look.rs` | Names and units of lights, surroundings and the camera. |
| `render.rs` | Tools, choices and progress of the Render page. |
| `modeling.rs` | Menus and adjustable numbers of mesh operations. |
| `adjustments.rs` | Adjustments of paint and height with their numbers. |
| `numbers.rs` | Ranges, steps, stretched sliders and how numbers are shown and typed. |
| `colors.rs` | sRGB, light, hue and hex, and the recently used colors. |
| `pictures.rs` | Pictures that arrive as data addresses. |

## Problem
Pentimento now has multiple native frontend implementations. They need a shared
place for framework-agnostic frontend state so Dioxus and egui do not each
maintain their own drifting copy of the same backend snapshot logic.

## Constraints
- Must remain lightweight enough to be depended on by multiple frontend crates.
- Must not absorb framework runtime code from Dioxus, egui, or webview hosts.
- Must continue to expose the `CompositeBackend` abstraction used by the
  capture-based frontend stack.

## Decision
Keep shared frontend contracts and native frontend state in `frontend-core`,
leaving framework-specific rendering and widget code in their own crates.

## Alternatives Rejected
- Duplicating the native snapshot state in each frontend crate: rejected because
  it would create immediate drift between Dioxus and egui.
- Moving native snapshot state into `crates/ipc`: rejected because it is a
  frontend-owned runtime convenience type, not a process-boundary contract.

## Invariants
- `frontend-core` stays free of frontend framework runtime dependencies.
- Shared native snapshot state remains derived solely from `crates/ipc`
  messages. Live layers and the nodes of an object's material are the exception:
  they show an edit until the report with its number arrives, and only that report
  has the last word.
- Words, ranges and starting values stand here once; what the renderer sends in
  a catalog is taken from there and never repeated.
- `take_commands` of `LiveLayers` and `ObjectSurface` is called in every frame or turn that may have
  edited a graph or masks.

## Revisit Triggers
- The shared native state grows application-level orchestration logic.
- Another frontend family requires a separate state model with different
  lifecycle assumptions.

## Dependencies
**Internal:** `crates/ipc`  
**External:** `thiserror`, `serde` and `serde_json` (graph documents), `image` (PNG only)

## Related ADRs
- `ADR-001` active frontends and contract ownership.

## Usage Examples
```rust
use pentimento_frontend_core::{apply_native_ui_message, NativeUiState};

let mut state = NativeUiState::default();
apply_native_ui_message(&mut state, &pentimento_ipc::BevyToUi::CloseMenus);
```

## API Consumer Contract
- Consumers may clone `NativeUiState` and store it inside frontend-specific
  resources or bridges.
- `apply_native_ui_message` updates only framework-neutral frontend snapshot
  state; callers own rendering and side effects.

## Structured Producer Contract
- Produces in-process snapshot values and CEF keyboard event values.
- Keyboard encoding keeps physical virtual keys separate from native text; shortcuts emit no printable characters. Native scan-code fidelity and IME lifecycle remain outside this encoder.
- Field semantics mirror the relevant `crates/ipc::BevyToUi` messages.
- No persisted artifact or versioned external schema is produced here.
