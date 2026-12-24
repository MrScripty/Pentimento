# crates/painting/src/poly_mesh/tools

## Purpose
The modeling operations of Edit mesh mode.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | Shared sentences for refusals and limits. |
| `transform.rs` | Moving, turning and scaling, with a share for every vertex. |
| `lift.rs` | Extruding faces and edges, insetting faces. |
| `bevel.rs`, `radial.rs` | Edges into flat or round strips, and the patches where they meet. |
| `cut.rs` | Loop cut, subdividing and connecting vertices. |
| `knife.rs` | Cutting along lines drawn on the view. |
| `merge.rs` | Merging vertices. |
| `dissolve.rs` | Deleting and dissolving. |
| `bridge.rs` | Bridging borders and filling holes. |
| `shade.rs` | Smooth and flat faces, hard edges and the side that faces look to. |

## Problem
Each operation must be exact, must leave a valid mesh, and is repeated with other
numbers while the user drags.

## Constraints
- An operation reads a mesh and a selection and returns a `Patch`. It never changes the
  mesh, so a preview can start again from the same state.
- What does not apply is refused with a sentence that says what to do.

## Decision
One file for each family of operations, with plain functions as entry points.

## Alternatives Rejected
- Changing the mesh in place: a preview would need an undo step for each movement.

## Invariants
- New faces look to the same side as the faces they come from.
- Faces without a sensible place on the texture get texture coordinates without area;
  `layout` finds room for them.
- One operation adds at most `MAX_ADDED` corners.

## Revisit Triggers
- An operation needs more than a mesh, a selection and a few numbers.

## Dependencies
**Internal:** `poly_mesh`
**External:** glam

## Related ADRs
None.
