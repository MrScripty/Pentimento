# crates/scene/src/look/scattering

## Purpose
Light that enters a surface, spreads below it and comes out elsewhere, as in skin, wax and the flesh of plants.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | The plugin, which materials scatter, and what cameras need for it. |
| `engine.rs` | What is added to the engine's shaders. |
| `pass.rs` | Draws the light that enters, before the scene. |
| `shaders/surface.wesl` | Reads the material, which `surface_shading.rs` writes. |
| `shaders/light.wesl` | Packs the light that enters, and gathers it around a point. |
| `tests.rs` | Pictures of the renderer beside what theory says. They need a graphics card. |

## Problem
The engine lights each point by what arrives there. In skin most of the light comes out some millimetres away, red farther than blue. Without that, skin looks like painted plaster, and thin parts stay dark against the light.

## Constraints
- All lights, shadows and surroundings count, as well as whatever else lights materials here.
- Edges are smoothed by drawing several samples, also in transparent and large pictures.
- Objects differ in how far light goes, also from place to place.
- About fifty places create or change materials of the standard type.
- A scene without such surfaces costs and looks what it did.

## Decision
Objects that scatter are drawn once more before the scene, to a texture with one sample. The program is a copy of the one that the engine made for the object, so lights and shadows are the same, but it writes the light that enters, with the depth of the point and a number of the object. While the scene is drawn, the material takes 12 to 96 samples around each point, and up to twice or four times as many in a saved picture. Each pixel turns them by another angle, so what is too few shows as fine grain and not as rings. They lie in the plane of the surface and are spread over distances as the light is, for each color. Each counts by how far the point that is seen there really is, so light crosses neither gaps nor steps. What the samples have in common is divided out, so no light is lost.

The light replaces the diffuse part of the material by the share that spreads. Reflections stay sharp. Where a point finds nothing around it, or the reach is below half a pixel, ordinary light takes over.

If light shines through thin parts, the sides that are turned away are drawn too, as seen from outside. They count by their true distance, so an ear glows and a head does not.

A light texel keeps 9 bits for each color and 5 for their exponent, so lamps a thousand times brighter than their surroundings stay what they are.

The texture takes the place of the one in which the engine has what is behind glass. Every camera has that place from the start, because adding it later would prepare all materials anew. An odd width of the texture says that its lower half has the far side.

## Alternatives Rejected
- A second output of the scene's own pass: the engine fixes the outputs of materials, and smoothing would mix objects.
- Blurring the finished picture: reflections and what is in front would blur as well, and edges would leak.
- A blur of its own between two passes: it cannot meet the smoothed edges of the scene, and needs the reach of each pixel in one more texture.
- The engine's deferred path: it draws without smoothed edges.
- Diffuse light and reflections in turns of a checkerboard: half the resolution of both.
- Spreading light in the texture of the object: it breaks at the seams of the UV layout, and costs the whole object where a corner is seen.
- Lighting each sample while gathering: a dozen times the cost of all lights.
- Tables of light by curvature: they know neither shadows nor thin parts.
- Thickness from a baked texture or the depth of shadows: the first is wrong once an object bends or is sculpted, the second knows only lights with such shadows.
- A material type of our own: every place that creates, copies or changes materials would need two ways.

## Invariants
- Nothing is drawn, and no texture is there, while nothing in view scatters.
- Programs of other materials are the engine's, to the letter.
- Lengths are those of the scene, whatever size the object has.
- Materials get these numbers only once all shaders are changed. The engine's own would take them for millions of steps in each pixel, and the card would be lost.

## Known Limits
- What the camera does not see gives no light, apart from the sides turned away. At the edge of the picture and beside something in front, light comes from fewer places.
- Behind the first side that is turned away nothing is known.
- Transparent materials do not scatter.
- Cards that allow a material fewer than 32 textures show no scattering, only the reflections of such surfaces.

## Revisit Triggers
- The engine offers scattering, or outputs that materials can add.
- Glass shows what is behind it. Its texture and this one would have to share one place.

## Dependencies
- `area_shadows/engine.rs` changes shaders of the engine too, and runs first.
- After Christensen and Burley 2015, "Approximate Reflectance Profiles for Efficient Subsurface Scattering", and Golubev 2019, "Sampling Burley's Normalized Diffusion Profiles".

## Related ADRs
None.
