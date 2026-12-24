# crates/painting/src/poly_mesh

## Purpose
The polygons of an object in Edit mesh mode and everything that can be done to them,
without a renderer or a window.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | `PolyMesh`: faces with any number of corners over shared vertices. |
| `import.rs` | Polygons from render triangles: welds vertices, joins flat triangles into quads and larger faces, finds creases. |
| `links.rs` | Which faces meet at an edge or a vertex. |
| `patch.rs` | A change as a difference: what moves, goes and is new. |
| `pieces.rs` | Cutting faces into pieces that stay joined to their neighbours. |
| `tools/` | The modeling operations. |
| `select.rs` | Selections, loops, linked parts, growing and soft falloff. |
| `pick.rs` | Elements under the pointer or in a box. |
| `shading.rs`, `triangulate.rs` | Normals and triangles for the renderer. |
| `layout.rs` | Room on the texture for new faces, and where old texels go. |
| `document.rs` | The saved form, checked on opening. |

## Problem
A render mesh has triangles, and separate vertices wherever normals or texture
coordinates differ. Modeling needs the faces, edges and corners a person sees.

## Constraints
- Meshes of a million polygons stay usable, so copies share unchanged parts and
  a change describes only what differs.
- This crate has no rayon; long loops use `crate::threads`.

## Decision
Faces hold their corners in one list, and texture coordinates and hard edges belong to
corners. Edges have no data of their own; `Links` finds them again after each change.

## Alternatives Rejected
- Extending `half_edge`: it holds triangles without corners of their own, and cannot
  hold edges with more than two faces, which imported meshes have.

## Invariants
- Every face has at least three different vertices, every vertex is used by a face,
  and all numbers are finite. `PolyMesh::check` tests this for every mesh built here.
- Undoing returns the earlier mesh to the last bit, because it is kept, not recomputed.
- A hard edge is hard if one of its corners says so.

## Revisit Triggers
- Data is added that belongs to edges or vertices, such as crease weights.

## Dependencies
**Internal:** `crate::unwrap`, `crate::surface_mesh`, `crate::threads`
**External:** glam, serde

## Related ADRs
None.
