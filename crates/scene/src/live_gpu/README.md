# crates/scene/src/live_gpu

## Purpose
Works out live layers on the graphics card, so that a changed material shows within a
few frames. `painting::procedural` says what a layer looks like and is the reference.

## Contents
| File | Description |
|------|-------------|
| `mod.rs` | The card that the renderer uses now, or none. |
| `card.rs` | Runs a plan: buffers, pieces of work, waiting, errors. |
| `pace.rs` | How large the next piece of work is. |
| `programs.wgsl` | One shader for each kind of step of a plan. |
| `rays.rs`, `rays.wgsl` | Occlusion, thickness and shadows by following rays. |
| `tests.rs` | Compares every node, mask and material with the processor. |

## Constraints
- **The card is shared** with the screen and with other programs. Work goes in pieces of
  a few milliseconds. Memory has a limit, and goes back when no live layer is left or
  nothing changed for two minutes.
- **An error must not reach Bevy,** which would end the program. Everything runs in
  error scopes. After any error the card is left alone and the processor does the work.
- Values of the surface come from `painting`, by the same code as for the processor.

## Decision
The shaders are fixed and a material is only numbers in a buffer, so a new graph costs
no compilation. `programs.wgsl` repeats `run.rs`, `noise.rs` and the parts of `blend.rs`,
`pixel_filter.rs` and `tip.rs` that these use; `rays.wgsl` repeats `bake.rs`. When a step
changes there, change it here.

A result of the card shows at once. When the settings rest, `live_layers.rs` has the
processor work the layer out again, and those are the numbers that stay.

## Invariants
- A material differs from the processor's by at most 0.002 of the range of a channel.
  Up to 0.2 % of the texels may differ more: those on the border between two pieces of a
  pattern, where the last bit decides for one side. For measurements by rays the limits
  are one ray of 64, and 0.5 %.
- Baking, merging and exporting refuse to start before the processor has confirmed, so
  they give the same on every machine.
- Saving waits for that too, but not longer than for anything else (5 seconds), and not
  during a sculpting session. A file saved then can hold the card's numbers. Opening it
  works the layer out again.

## Checks
The tests need a graphics card. `WGPU_ADAPTER_NAME` chooses one, such as `Intel`.
- `cargo test -p pentimento-scene --features mesh_painting,selection live_gpu -- --ignored`
- the same with `live_show` for the way from a command to the textures and the file.
