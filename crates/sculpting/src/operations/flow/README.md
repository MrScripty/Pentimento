# crates/sculpting/src/operations/flow

## Purpose
Rebuilds a surface from even, mostly four-sided faces whose edges follow the way the surface
bends, its sharp edges and borders, and the guides drawn on it.

## Contents
| File | Description |
|------|-------------|
| `mod.rs` | `flow()`, its settings, wanted face sizes and directions, checks of the result. |
| `prepare.rs` | The working surface: triangles of a suitable size, closed, with all lines along its edges. |
| `lines.rs` | Borders, sharp edges and guides as edges of a surface. |
| `field.rs` | A direction and a grid corner for each vertex, found on ever finer versions of the surface. |
| `extract.rs` | Merging the working surface to the vertices of the result. |
| `polygons.rs` | Pairing triangles into four-sided faces and making them regular. |
| `specks.rs` | Parts too small for faces of the wanted size: they stay as a few triangles. |
| `nearest.rs` | Nearest points of the original surface and its lines. |
| `tests.rs` | Quality and correctness on simple shapes and a rough sculpt. |

## How it works
All lengths inside are measured in edge lengths of the result.

The directions and places of the edges follow the method of "Instant Field-Aligned Meshes"
(Wenzel Jakob, Marco Tarini, Daniele Panozzo, Olga Sorkine-Hornung, 2015): a field of crosses
and a field of grid corners, both smoothed between neighbors from coarse to fine. The
directions in which the surface bends come from the curvature tensor of "Restricted Delaunay
Triangulations and Normal Cycle" (David Cohen-Steiner, Jean-Marie Morvan, 2003). The code was
written for this crate from the papers.

The rest differs from that method. The result is made by merging edges of a closed surface,
and only merges that keep it a surface are done. So the result has the same parts and handles
as the object and cannot tear. Lines are rows of edges of the working surface and only merge
along themselves, so a row of edges of the result lies on every line. Openings are closed
during the work and opened again at the end.

## Rules
- The result is checked at the end. If a face is turned over, sharp edges near it are given up
  and the grid is laid again. Anything that still is not a whole surface is an error, never a
  result.
- `SurfaceMesh::diagonals` says which triangles are halves of a four-sided face, and
  `SurfaceMesh::polygons` lists the faces as they are meant. Every edit of a triangle has to
  dissolve its face, see `TriMesh::other_half`.
