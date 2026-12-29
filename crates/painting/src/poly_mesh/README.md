# crates/painting/src/poly_mesh

## Purpose
The polygons of an object in Edit mesh mode and everything that can be done to them,
without a renderer or a window.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | `PolyMesh`: faces with any number of corners over shared vertices, and the difference between two states. |
| `store.rs` | Arrays, lists and marks in pages that copies share. |
| `import.rs` | Polygons from render triangles: welds vertices, joins flat triangles into quads and larger faces, finds creases. |
| `links.rs` | Which faces meet at an edge or a vertex. |
| `patch.rs` | A change as a difference: what moves, goes and is new, applied in place or by building anew. |
| `pieces.rs` | Cutting faces into pieces that stay joined to their neighbours. |
| `tools/` | The modeling operations. |
| `select.rs` | Selections, loops, linked parts, growing and soft falloff. |
| `search.rs` | An order of faces that keeps near ones together, and a tree of boxes over it. |
| `pick.rs` | Elements under the pointer or in a box. |
| `shading.rs` | Normals and tangents for the renderer, for all polygons or only those that changed. |
| `triangulate.rs` | Triangulates concave faces for editing, restoration and import. Reports scratch space and supports fallible allocation. |
| `room.rs` | Which texels belong to faces, which faces have none, and where it is free. |
| `layout.rs` | Places on the texture for new faces, and where their paint comes from. |
| `document.rs` | The saved form, checked on opening. |
| `tests.rs`, `local_tests.rs`, `texture_tests.rs` | The tools, that following changes equals starting anew, and that the texture is divided by plain rules. |

## Problem
A render mesh has triangles, and separate vertices wherever normals or texture
coordinates differ. Modeling needs the faces, edges and corners a person sees.

## Constraints
- The amount of geometry has no fixed limit, only the numbers of 32 bits
  (`MAX_CORNERS`) and the memory (`crate::memory`). A small change of a mesh with
  millions of faces costs about as much as the part it touches.
- This crate has no rayon; long loops use `crate::threads`.

## Decision
Faces hold their corners in one list, and texture coordinates and hard edges belong to
corners. Edges have no data of their own; `Links` finds them.

All arrays are divided into pages, and copies of a mesh share the pages that are equal. A
small patch of a large mesh is applied in place: removed faces, vertices and edges leave
holes and new ones get numbers at the end, so that `Links`, the search tree, selections and
the display only follow the difference. A mesh with many holes, a large patch or a small mesh
is built anew instead, without holes. Loops over numbers therefore ask `has_face`,
`has_vertex` and `has_edge`, or use `faces()`, `vertices()` and `edges()`; arrays by number
have `face_slots()` places, not `face_count()`. A saved document has no holes.

## Alternatives Rejected
- A tree of patches or chunks with numbers of their own: every tool would have to
  translate numbers at the seams.
- Extending `half_edge`: it holds triangles without corners of their own, and cannot
  hold edges with more than two faces, which imported meshes have.

## Invariants
- Every face has at least three different vertices, every vertex is used by a face,
  and all numbers are finite. `PolyMesh::check` tests this for every mesh built here.
- Undoing returns the earlier mesh to the last bit, because it is kept, not recomputed.
- A hard edge is hard if one of its corners says so.
- Links and trees that followed changes give the same answers as new ones.
- However many threads work on it, the result is the same to the last bit.
- A face with texels of its own keeps its texture coordinates when others need room, unless
  the whole object has to be laid out again.

## Revisit Triggers
- Data is added that belongs to edges or vertices, such as crease weights.

## Dependencies
**Internal:** `crate::unwrap`, `crate::surface_mesh`, `crate::weld`, `crate::threads`, `crate::memory`
**External:** glam, serde

## Related ADRs
None.
