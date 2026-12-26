# crates/sculpting/src/operations/flow

## Purpose
Rebuilds a surface from even, mostly four-sided faces whose edges follow the way the surface
bends, its sharp edges and borders, and the guides drawn on it. Reduces the four-sided faces of
a surface that has them already.

## Contents
| File | Description |
|------|-------------|
| `mod.rs` | `flow_from()`, its settings, wanted directions, tries for a distance, checks of the result. |
| `original.rs` | The surface that all is made from, prepared once for any number of results. |
| `planner.rs` | Results for settings that keep changing. It keeps what they have in common. |
| `prepare.rs` | The working surface: triangles of a suitable size, closed, with all lines along its edges. |
| `lines.rs` | Borders, sharp edges, texture seams and guides as edges of a surface. |
| `sizes.rs` | How long edges shall be at every place, for a number of faces or a distance. |
| `field.rs` | A direction and a grid corner for each vertex, found on ever finer versions of the surface. |
| `fit.rs` | Moving vertices of a result that is a little too far from the original. |
| `extract.rs` | Merging the working surface to the vertices of the result. |
| `polygons.rs` | Pairing triangles into four-sided faces and making them regular. |
| `specks.rs` | Parts too small for faces of the wanted size: they stay as a few triangles. |
| `coarsen.rs` | `reduce_from()`: taking faces out of a surface where the shape needs them least. |
| `chords.rs` | Rows of four-sided faces, from edge to opposite edge. |
| `tests.rs`, `coarsen_tests.rs` | Quality and correctness on simple shapes and a rough sculpt. |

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

### Sizes
The wanted length of an edge is `strongest bend / bend here` to the power of the strength, but
at most `FlowSettings::largest`, and grows by at most `sizes::GRADE` for each unit of way. Where
faces grow some rows have to end, and each end leaves one vertex with three and one with five
faces. That is not a flaw of the method: `n` rows cannot become `n / 2` otherwise. The working
surface gets triangles that fit these sizes. In the change between sizes the edges turn along
the way in which they grow, so that only one of both sets of rows ends.

For a wanted distance the first sizes come from the height of an arc over its chord. The
distance that this gives is measured in both directions, and the sizes are corrected where it
was too large or needlessly small.

### Reducing
`coarsen.rs` starts from the faces that are there. Triangles are paired first. A whole row of
faces is taken out, or two opposite corners of one face are joined, whichever changes the shape
least by the quadrics of Garland and Heckbert (1997). Rows are the polychords of "Quadrilateral
mesh simplification" (Daniels, Silva, Shepherd, Cohen, 2008); joining corners and mending the
connections after it follows "Practical quad mesh simplification" (Tarini, Pietroni, Cignoni,
Panozzo, Puppo, 2010). When hardly any face can go without crooked ones beside it, the faces
are evened out before the next round. Triangles go by joining the ends of a side, which
pushes them along until they find a partner; this is how the many faces at the pole of a ball
get fewer. Borders, sharp edges and texture seams only lose vertices along
themselves, and masked vertices stay. The texture is read from the original at the end.

### Trying settings
`Planner` answers for many settings from one original. It keeps what only depends on the
original: working surfaces, coarser copies of it, how much it bends and states on the way of a
reduction. `Planner::draft` works on a coarser copy with fewer rounds and does
not measure. `Planner::finished` gives exactly what `flow_from` and `reduce_from` give, so no
result depends on what was tried before.

## Rules
- Everything is made from an `Original`, never from an earlier result.
- Long loops ask the `Cancel` they were given, so that a result nobody wants any more ends soon.
- The result is checked at the end. If a face is turned over, sharp edges near it are given up
  and the grid is laid again. Anything that still is not a whole surface is an error, never a
  result.
- `SurfaceMesh::diagonals` says which triangles are halves of a four-sided face, and
  `SurfaceMesh::polygons` lists the faces as they are meant. Every edit of a triangle has to
  dissolve its face, see `TriMesh::other_half`.
