# crates/egui-ui/src/paint

## Purpose
Paint mode: options along the top, tools at the left, and the dock with color, brushes,
material, projection and layers.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | Order of the dock, and what is open while painting. |
| `options.rs` | What the chosen tool offers. |
| `operations.rs` | Menus and cards for work on the whole layer, texture size and export. |
| `color.rs` | The two colors, palette, recent colors, and shades for masks. |
| `brush.rs` | Everything that makes up a brush. |
| `material.rs` | Roughness, metal and height that a stroke lays on an object. |
| `canvas.rs` | Projecting a canvas onto objects. |
| `layers.rs` | The list of layers with moving, renaming, locks and masks. |
| `live.rs` | Material and masks of a layer that fills itself. |
| `gallery.rs` | Materials to start from, with pictures. |

## Problem
Canvases and objects have layers with different commands and abilities, but are painted
with the same tools and shown in the same places.

## Constraints
- A stroke holds everything that the renderer would refuse until it ends.
- Sections must not jump while the brush is used.

## Decision
One list of rows from `frontend_core::layer_rows` serves both, and `layer_command` turns
an edit into the command of the target. Cards for operations stand beside the work, so
that their result stays in view, and stay open for another try.

## Alternatives Rejected
- Separate docks for canvas and object: most of their contents are the same.

## Invariants
- `held` is the only place that decides whether layers may change.
- Live masks and materials show an edit at once; only the numbered report of the renderer replaces it.

## Revisit Triggers
- Layers get groups.

## Dependencies
**Internal:** `widgets/`, `graph/`, `brushes.rs`, `pentimento-frontend-core`, `pentimento-ipc`
**External:** `egui`

## Related ADRs
None.
