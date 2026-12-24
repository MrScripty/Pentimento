# crates/scene/src/mesh_edit

## Purpose
Edit mesh mode in the scene: keys, pointer and commands become modeling operations of
`painting::poly_mesh`, and the result returns to the object.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | The mode: entering, leaving, commands and what interfaces are told. |
| `session.rs` | Polygons, selection, running preview and steps for undoing. |
| `control.rs` | What each key, click and tool does. |
| `drag.rs` | Numbers from dragging, typing, snapping and axis locks. |
| `view.rs` | The camera as seen from the object. |
| `display.rs`, `overlay.rs`, `shaders/` | Faces, wires, points and handles on the screen. |
| `object.rs` | Reading and writing the mesh asset, its texture layout and its paint. |
| `tests.rs` | The mode through its real commands, keys and pointer. |

## Problem
Modeling needs polygons, while painting, sculpting and rendering use the triangles of
the mesh asset. Both have to stay the same object.

## Constraints
- Nothing is rebuilt in frames in which nothing changes, and a change uploads only the
  groups of faces it touches.
- Other modes must never see a half-finished operation.
- Opening more than half a million triangles takes seconds, so it is announced first.

## Decision
The object is hidden during the mode and its polygons are shown instead. The mesh asset
is written once, when the mode ends or the project is saved. `ModelPolygons` on the
object remembers the polygons, and counts only as long as the asset still matches.

## Alternatives Rejected
- Writing the asset after every step: painted textures would be laid out again each time.

## Invariants
- `Session` alone owns polygons and selection. Interfaces show what `report` sends.
- Looking at an object without changing it leaves its asset untouched.
- Paint follows the surface when new faces need another texture layout. Steps from
  before that layout cannot be undone afterwards.

## Revisit Triggers
- Several objects are edited together.

## Dependencies
**Internal:** `painting::poly_mesh`, `camera`, `gizmo`, `uv_layer_scene`, `pentimento_ipc`
**External:** bevy

## Related ADRs
None.
