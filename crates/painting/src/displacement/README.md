# crates/painting/src/displacement

## Purpose
Moves the vertices of a surface by the height that is painted on it.

## Contents
| File | Description |
|------|-------------|
| `mod.rs` | `Vertices`: a render mesh and which of its vertices are one place. |
| `height_map.rs` | `HeightMap`: height of all visible layers, read like a filtered texture. |
| `offset.rs` | The way of one vertex, from the sides that meet in it. |
| `finer.rs` | Splitting triangles in four without changing the surface. |
| `shown.rs` | `ShownSurface`: pieces for the renderer, moved one by one, and rays against them. |
| `whole.rs` | `Whole`: all pieces joined, with their own normals and the normal map that is left. |
| `polygons.rs` | Baking into polygons: dividing faces into four-sided ones, then moving them. |
| `tests.rs` | Numbers: positions against the height map, closed seams, rays, normals. |

## Problem
Height is a length along the normal. Where a render mesh has a texture seam or a hard
edge, one place has several vertices with other heights or other normals. Moved on
their own they would open the surface.

## Constraints
- All copies of a vertex move alike to the last bit.
- Painting at five million faces moves only what lies under the brush.
- This crate has no rayon; long loops use `crate::threads`.

## Decision
All sides of a place are collected and sorted, then one way is worked out from them:
the normal times the height where there is one normal, otherwise the point that lies as
far out from every side as its own height says (least squares).

The shown surface keeps the normals and tangents of the surface at rest. The normal map
of the painted height tilts them, and it holds all slopes, coarse and fine. Geometry
therefore gives silhouette, shadows and picking, and the normal map all of the shading,
so nothing counts twice however coarse the mesh is.

Other programs light the triangles they are given. `Whole` therefore has normals that are
turned as far as the triangles were, and `remaining` works out for each texel which normal
the map must hold on top of those to look the same as here. Slopes that the triangles show
leave the map in this way, and finer ones stay.

Pieces follow a space-filling curve, have 16-bit indices and know the cells of the
height map they read. Boxes around 64 triangles make rays fast without a tree that would
have to be rebuilt with each dab.

Baking divides without rounding. Polygons are cut where their triangles are drawn: a
four-sided face is divided on its diagonal, others triangle by triangle. The divided
surface is therefore exactly the one that was seen before it moves.

## Alternatives Rejected
- Moving vertices in the vertex shader: seams would open, and picking, brushes and
  baking need the positions here anyway.
- New normals from the moved geometry: a normal map on top would count every slope the
  mesh can carry twice.
- A cut-off angle between "smooth" and "hard" corners: vertices would jump when it is
  crossed.

## Invariants
- `settle` runs before `offset`; the order of the sides is part of the result.
- A bound of `HeightMap::most` never shrinks while the map is updated in place.
- Parts of triangle `f` after `n` splits are the triangles from `f << 2n`.

## Usage
```rust
let map = HeightMap::of(document, None, None);
let vertices = Vertices::new(&mesh, &positions, &normals, &tangents, &uvs)?;
let mut shown = ShownSurface::new(&mesh, vertices, 0, &map, 1.0);
let changed = shown.update(&[region], &map, 1.0);
```
