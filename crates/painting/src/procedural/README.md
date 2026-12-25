# crates/painting/src/procedural

## Purpose
Masks and materials that are worked out from the shape of an object: node graphs of
patterns in space, and stacks of masks such as worn edges or dust that settled on top.

## Contents
| File | Description |
|------|-------------|
| `catalog.rs` | The one table of nodes, masks, settings, ranges and names. |
| `document.rs` | Graphs and mask stacks as they are saved, and their checks. |
| `program.rs` | Compiles a document into a flat list of steps. |
| `run.rs` | Runs the steps over batches of texels on several threads. |
| `inputs.rs` | What is known of each texel, and measurements that are kept. |
| `bake.rs` | Slow measurements: occlusion, thickness, shadows. |
| `noise.rs` | Noise, cells and patterns. |
| `plan.rs` | The same steps as plain numbers, for an evaluator outside this crate. |
| `measure.rs` | What such an evaluator needs to follow rays through the object. |
| `preview.rs` | Pictures of materials and nodes on a sample object. |
| `builtin.rs`, `materials/` | Materials to start from, as ordinary documents. |

## Constraints
- No engine types: everything here runs and is tested without a renderer.
- Documents come from files and are checked in full before they are compiled.
- Lengths in documents are centimetres; in programs they are metres. Colors are linear.

## Decision
A document is compiled for each change, which takes microseconds, and then run over
all texels. Values travel as lanes of one number per point: a vector is three lanes,
so conversions cost nothing and loops over a lane are easy for the compiler to widen.

`run.rs` is the reference. `scene/src/live_gpu` runs the plans of `plan.rs` on the
graphics card to show a change sooner. Its numbers differ by less than can be seen,
and are replaced by those of the reference when the settings rest. When a step or a
pattern changes here, its shader has to change with it, and the tests there compare
both. `plan.rs` names no engine and no card.

`Program::prints` tells which channels a change reaches, and `Program::only` leaves out
what the other channels do not need.

## Invariants
- A result depends on the place on the surface and never on the texture layout,
  except where an artist asks for the layout: places and directions on the texture
  and random values for its parts.
- Edges, creases, top, height and noise masks equal `surface_fill::mask_coverage`.
- Moving or turning an object keeps every measurement; only its size discards them.
- Changing a slider measures nothing again unless the slider is a reach.
- Equal inputs give equal bits, whatever the number of threads.

## Checks
- `cargo test -p painting --lib procedural`
- `cargo run -p painting --release --example procedural_profile` for speed.
- `cargo run -p painting --example material_pictures -- <graphs> <pictures>` to look
  at materials.
