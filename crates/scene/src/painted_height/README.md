# crates/scene/src/painted_height

## Purpose
Shows the height painted on an object in the way the user chose, and bakes it into the
object's geometry.

## Contents
| File | Description |
| ---- | ----------- |
| `mod.rs` | The setting of an object, its commands and what interfaces are told. |
| `display.rs` | Pieces that show a displaced object, and rays against them. |
| `bake.rs` | Baking on a thread, installing the result, and the undo step. |
| `tests.rs` | Everything through the real commands, with undo, save and open. |
| `passage_tests.rs` | Entering and leaving sculpting with a large object, against the short way. |
| `tests/export.rs` | Displaced objects in files of other programs, read again and compared. |

## Problem
Height painted on layers is a length at each texel. A normal map shows its slopes but no
outline. Moving the object's own mesh would destroy what files, tools and undo rely on.

## Constraints
- The object's geometry, paint and texture coordinates do not change while it is only shown.
- A dab uploads only the pieces under it, also at five million triangles.
- Height never counts twice, neither with the normal map nor after baking.

## Decision
A displaced object is hidden through its render layers, and entities below it show pieces
of the moved surface (`painting::displacement`). Transform, visibility and material stay
those of the object. Modes that hide the object themselves take over through
`Displaced::give_way`; sculpting moves its own chunks instead (`sculpt_mode/height.rs`).
When a large object leaves sculpting, its pieces and normal map are made on a thread before
that (`sculpt_mode/repaint.rs`) and `show_made` puts them in place in the same frame.

Brushes, picking and outlines use what is seen: `raycast` finds the shown point and the
point of the real surface below it.

Baking works on a copy on a thread. The result is installed only if geometry and paint are
still those it started with. The object then gets a mesh of its own, and `PutAway` clears
the height or hides it. In object and paint mode a `Baked` step of the scene history holds
the other side. While sculpting, the bake is an operation of `sculpt_mode/operations.rs`
and `PutAway` follows the texture layouts of its history (`sculpt_mode/layout.rs`).

## Alternatives Rejected
- Replacing the mesh asset while displaced: every tool would need to know the difference
  between shown and own geometry, and a crash or a save could lose the original.
- Baking on the main thread: seconds of standstill at a million triangles.
- Freezing live layers when their height is baked: only the height is in the geometry, and
  the rest of the material can stay editable.

## Invariants
- Pieces are `HeightPiece` entities, never scene objects: they are not selected or saved.
- `show_displaced` runs before the marks of painted tiles are cleared.
- A live layer exchanges whole textures without marking tiles, see `live_show.rs`. It
  calls `Displaced::repaint` then, or the moved surface would keep the old height.
- Nothing is sent to an interface before it asked, and nothing twice.
- A refused bake changes nothing.

## Revisit Triggers
- The renderer offers displacement with tessellation.
- The paint history can hold steps that change height and geometry.

## Dependencies
`crates/painting` for positions, `crates/sculpting` for splitting and baking triangle
surfaces, `crate::look` for the scene history.

## Related ADRs
None.
