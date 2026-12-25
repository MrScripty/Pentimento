# crates/scene/src/mesh_edit

## Purpose
Edit mesh mode in the scene: keys, pointer and commands become modeling operations of
`painting::poly_mesh`, and the result returns to the object.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | The mode: entering, leaving, commands and what interfaces are told. |
| `session.rs` | Polygons, selection, running preview and steps for undoing. Decides what is done at once and what in the background. |
| `work.rs` | Work on a thread of its own. |
| `control.rs` | What each key, click and tool does. |
| `drag.rs` | Numbers from dragging, typing, snapping and axis locks. |
| `view.rs` | The camera as seen from the object. |
| `display.rs` | The entities that show the polygons, in groups of faces. |
| `group_mesh.rs`, `dirty.rs`, `detail.rs` | The meshes of a group, which groups a change touches, and which are near enough for wires and points. |
| `lines.rs` | Handles and the lines of running tools. |
| `overlay.rs`, `shaders/` | The material of wires, points and tinted faces. |
| `object.rs` | Reading and writing the mesh asset, its texture layout and its paint. |
| `tests.rs`, `tests/` | The mode through its real commands, keys and pointer, and times for large and painted objects. |

## Problem
Modeling needs polygons, while painting, sculpting and rendering use the triangles of
the mesh asset. Both have to stay the same object.

## Constraints
- Nothing is rebuilt in frames in which nothing changes, and a change uploads only the
  groups of faces it touches.
- Other modes must never see a half-finished operation.
- The amount of geometry has no fixed limit. Small changes of large objects fit into a
  frame. What takes longer runs in the background and shows its progress. Esc cancels
  opening and operations, but not writing the object back when the mode ends. Work that
  needs more memory than is free is refused before it begins.
- Opening more than half a million triangles takes a while, so it is announced first.

## Decision
The object is hidden during the mode and its polygons are shown instead. The mesh asset
is written once, when the mode ends or the project is saved. `ModelPolygons` on the
object remembers the polygons, and counts only as long as the asset still matches. The steps
for undoing stay with the object, and with them the neighbours and the search tree, so an
object that is opened again without other changes is there at once.

Writing looks at every face once to see which texels are taken. Only faces without some get
a place, and only their texels are copied; all other paint stays to the last bit. Triangles
are drawn again only in parts whose faces or neighbours changed, if the asset is the one that
this mode wrote before. What paint tools need of a large mesh is made by a thread afterwards,
so live materials follow it a few seconds later. While the mode is on, `SurfaceCache` does
not read the hidden mesh again; it is told when the mode writes it.

Copies of a mesh share memory, so a thread gets a copy of all it needs, and an undo step
costs what it changed. Previews in the background skip orders that newer ones replaced. Keys,
clicks and commands that come during such work are kept for a second and then follow in order.

The display compares the state it shows with the one of the session. A few changed groups are
replaced in the same frame. After a larger change a thread finds the groups that differ and
draws them, and they are replaced together. If that is a third of the object or more, all
groups are made anew and hidden until the last one is there. Wires and points of large
objects are drawn only where they are a few pixels apart. A project that is saved during this
mode waits until the object has its new mesh.

## Alternatives Rejected
- Writing the asset after every step: painted textures would be laid out again each time.

## Invariants
- Groups that `dirty.rs` leaves out look exactly as if they were drawn again.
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
