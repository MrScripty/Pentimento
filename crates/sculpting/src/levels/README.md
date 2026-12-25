# crates/sculpting/src/levels

## Purpose
Detail levels of a sculpt: change large forms on a coarse level and find the fine detail of
the levels above moved and turned with them.

## Contents
| File | Description |
|------|-------------|
| `mod.rs` | The stack of levels and its changes: show, add, delete. |
| `topology.rs` | Connectivity of one level and how it follows from the one below. |
| `step.rs` | One step of Loop subdivision: rounding, fitting, and detail in local frames. |
| `relief.rs` | Heights of one level over a lower one, for baking into textures. |
| `data.rs` | The levels in a project file, and their checks. |

## Problem
An artist finds late that a face is too long. Changing it on a surface of five million faces
means pushing every pore around. The change belongs on a surface of a few thousand faces,
and the pores should follow.

## Constraints
- The shown surface is an ordinary `ChunkedMesh`. Strokes know nothing of levels.
- Going down and up again without a change returns the same surface, but for rounding once.
- Changing between levels of five million faces takes about a second.
- Undo keeps complete states, so levels share every array that does not change.

## Decision
- **State.** `Levels` holds the lowest level, and for each higher one its offsets from the
  smooth subdivision of the level below. The shown level lives in the chunks. Its changes
  are taken in when the level changes, not after each stroke.
- **Numbering.** Subdividing keeps the numbers of vertices and appends one vertex for each
  edge, so connectivity never has to be stored for more than the lowest level and does not
  depend on chunks. `Levels::places` connects the vertices of the chunks to it.
- **Frames.** Offsets are measured along two tangents and the normal of the smooth surface.
  The tangents weight all neighbors by the cosine and sine of their place around the vertex,
  the limit tangents of Loop's scheme. They turn with the surface and vary evenly.
- **Going down.** A change of a high level is averaged for each vertex of the level below,
  and what this misses is averaged once more. A large bulge made high arrives low in full,
  grain by about a quarter over two levels. The rest stays as detail.
- **Baking.** `add_flat` adds a level with the shape of the one below, not a rounded one.
  What rounding would have moved is kept as detail. Painted height is baked into it.
- **Topology.** Dynamic detail and rebalancing of chunks do nothing while levels exist.
  Operations that build a new surface return one without levels. The state before is in
  the history, so undo brings the levels back.
- **Four-sided faces.** The lowest level remembers which edges lie inside four-sided faces.
  A half of such a face divides into parts of four smaller ones, so every level has them.
- **Masks.** Every level remembers its mask. A higher level is updated where the mask below
  it changed; other places keep what was painted there.

## Alternatives Rejected
- Averaging only once: it blurs forms of a few faces of the lower level to half their height.
- The exact least-squares fit: it leaves the least detail, but most of the grain then arrives
  low as bumps, and forms are exaggerated there to survive the rounding.
- Storing offsets in object space: detail would not turn with the form.
- Taking changes in after every stroke: costs a pass over all levels for each one.

## Invariants
- The numbering, `Topology::starts` and the frames are part of the file format. Changing any
  of them turns the detail of saved projects into noise.
- `ChunkedMesh::levels` is only valid while no triangle and no chunk is added, removed or
  renumbered. Code which does that must drop it.
- The result does not depend on the number of threads or on the chunks.

## Revisit Triggers
- Creases that stay sharp through subdivision. Today every new level rounds hard edges.

## Dependencies
**Internal:** `chunking` (surface and chunks), `operations` (limits, building chunks), `normals`.
**External:** glam, rayon, serde.

## Related ADRs
None.

## Usage Examples
```rust
use sculpting::{LevelChange, Operation};

let fine = Operation::Level(LevelChange::Add).apply(&mesh)?;
let coarse = Operation::Level(LevelChange::Go(0)).apply(&fine)?;
let relief = sculpting::levels::relief(&fine, 1, 0)?;
```

## API Consumer Contract
- Levels count from 0 here and from 1 in the interface.
- `SculptingPipeline::install` makes a change one undo step. `step_to_level` tells when the
  history already holds the wanted level.
- `relief` returns the lower level with the vertices and triangles of the higher one; the
  heights are distances along its normals in mesh units, positive outward.

## Structured Producer Contract
- `LevelData` is the optional `levels` field of a saved surface. It is absent for a surface
  without levels. Reading checks sizes before allocating, finite values, single fans, and
  that the triangles in the chunks are exactly those of the shown level.
