# crates/scene/src/look/light_pattern

## Purpose
Patterns that spot and directional lights shine through: the net of light under water, or a picture from a file.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | Makes the textures that lights need, moves them, and enters them into the engine's table. |
| `caustics.rs` | Follows rays through waves and counts where they arrive. |
| `slide.rs` | Pictures from files, as the project keeps them. |
| `shaders/pattern.wesl` | What every place of a surface reads from the table. |

## Problem
The engine lights surfaces through a texture, but only through its red channel, always at full size and without movement. Lines of light far away would then flicker, and pictures would lose their colours.

## Constraints
- A net has to do as the main light: thin lines many times brighter than an even light, between dark cells.
- Switching a net on must not change how bright the scene is.
- Objects must not vanish while the graphics card prepares for the first pattern.
- The engine reads at most eight textures of this kind, all in the same way, and only on graphics cards with binding arrays.

## Decision
Nets are made on the processor from rays through a sum of waves that fit the tile a whole number of times. Every ray arrives somewhere, so the average is one. They are kept in a format for bright light, with smaller versions for places that are far away. One net is made for each of twenty steps of sharpness that a light uses, on another thread, and the last pattern stays until then.

The engine's table of light textures is filled with numbers of our own after the engine has filled it. `area_shadows/engine.rs` replaces the lines that read it with calls to `light_pattern`. The table and its textures are part of every program already, so a first pattern needs no new ones.

The same table carries the water or haze of `../medium/`, which is always its first entry, to materials of transparent objects.

The shader lays the net out twice, at another angle, and goes slowly from one to the other across the ground. One repetition is then not seen on a wide floor, and the average stays.

## Alternatives Rejected
- `SpotLightTexture` and `DirectionalLightTexture`: red only, without smaller versions, size or movement.
- Making the net in the shader: a net without folds has no thin lines, and with folds it needs many rays for each pixel.
- The product or the smaller one of two nets, as games do: the average then depends on the pattern.

## Invariants
- `light_pattern` gives one for a light without a pattern, and one on average for a net.
- Nothing is worked out on the processor while a pattern stands still, and only its place while it drifts.
- Every texture here is read with the same sampler.
- A saved picture shows the moment in which it was asked for.

## Revisit Triggers
- Bevy reads light textures with colour, smaller versions and a transform of their own.
- Lights of other kinds should have patterns: point lights need a cube, and area lights another way to be lit.

## Dependencies
- Bevy's `RenderClusteredDecals`, and its feature `pbr_light_textures`. `image` for files.

## Related ADRs
None.
