# crates/egui-ui/src/sculpt

## Purpose
Sculpt mode: options along the top, tools at the left, and the dock with brush, levels,
mesh, mask, filters and display.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | Options, tools, brush, mask, filters and shading. |
| `levels.rs` | Detail levels: showing, adding and deleting. |
| `mesh.rs` | Detail that strokes add, subdividing, remeshing, reducing and mirroring. |
| `flow.rs` | Remeshing to four-sided faces, and its guides. |
| `preview.rs` | Trying a remesh or a reduction on the object before it changes. |

## Problem
Some work on millions of faces takes seconds. The numbers for it are prepared first and
sent with a button.

## Constraints
- Nothing may be changed during a stroke or long work, except how the object is shown.

## Decision
`Sculpt` keeps prepared numbers. They are forgotten when the mode or project changes.
Everything else comes from the reports.

## Alternatives Rejected
- Changing the object while a bar is dragged: it takes too long. Remeshing to quads and
  reducing have a preview instead, which never changes the object.

## Invariants
- `sculpt_locked` of the shared state decides whether controls are locked.

## Revisit Triggers
- Operations get a preview.

## Dependencies
**Internal:** `widgets/`, `brushes.rs`, `pentimento-frontend-core`, `pentimento-ipc`
**External:** `egui`

## Related ADRs
None.
