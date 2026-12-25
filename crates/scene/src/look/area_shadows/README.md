# crates/scene/src/look/area_shadows

## Purpose
Soft shadows of area lights: sharp at a contact, softer with distance, and shaped by the size and sides of the light.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | The plugin, and the plan of what is drawn in each frame. |
| `net.rs` | Points of a light that its shadow is seen from. |
| `maps.rs` | Turns depth from the engine into the maps that shaders look into. |
| `engine.rs` | Adds the shadows to the engine's shaders. |
| `shaders/unfold.wesl` | Depth cubes to maps, and smaller versions of the maps. |
| `shaders/rays.wesl` | Looks along rays in the maps; part of the two others. |
| `shaders/resolve.wesl` | Finds out once how much light arrives at what a light sees. |
| `shaders/lookup.wesl` | Takes that in all materials, or follows rays where it is not enough. |
| `tests.rs` | Pictures from the renderer beside shadows by rays, and timings. |
| `tests/changes.rs` | Several lights, holes and glass, and that every change is noticed. |
| `tests/editor.rs` | The same in the whole editor: sculpting, paint, undo, panoramas and saved pictures. |
| `tests/surroundings.rs` | Not about shadows: reflections of the surroundings, and changing them. It uses the same way of looking at pictures. |

## Problem
The engine lights surfaces with rectangles but has no shadows for them. One map from the middle of a large light does not know what other parts of it see, and many maps for each frame cost too much.

## Constraints
- Objects are sculpted while they cast shadows, with millions of triangles.
- All materials show the shadows, also those of paint and sculpting.
- The same code runs on integrated graphics.
- Nothing is paid while no area light has shadows.

## Decision
A light is seen from 4 to 64 points. Each point answers for its own part of the rectangle: a pixel asks how far up the way to the light something is, and then looks along rays to that whole part. Four points are drawn per frame. While anything changes, a light has these four; at rest more are added, and then nothing is drawn until the next change. So depth is only drawn when a shadow can have changed.

The rays are the costly part, so their result is kept too: for all that the first four points see, a layer holds how much light arrives. Most pixels only take it from there. Rays per pixel are left for places that none of the four sees, which is mostly the inside of shadows, and for edges sharper than the layer's texels. This made one light at rest several times cheaper on integrated graphics.

On a machine that takes more than a twentieth of a second for a frame, some frames leave the shadows as they are while something moves.

The number of lights decides how many layers each one gets. When it changes, the texture is replaced by one that is divided in another way. What is shown is copied there, so other lights lose nothing until they are drawn again.

What a shadow depends on is summed up in one number: place, shape and visibility of each object, and what its material lets through. Meshes and pictures that change where they are count by the engine's events, and paint by the texels that wait for the graphics card, for which there is no event.

Sources of light that give no light stand at the points, and the engine draws their depth as for every light. Materials get the maps through the binding of the engine's tables for area lights, in a texture that also holds those tables. The shaders of the engine are changed when they are loaded.

## Alternatives Rejected
- One map with a search for blockers: wrong near objects that are small beside the light.
- Only averages of many maps: steps are visible in wide shadows, and each change costs all maps.
- Rays against a hierarchy of triangles: it has to be built again with every stroke of a brush.
- Rays by the graphics card: experimental in `wgpu`, and missing on many cards.
- Rays in the picture: they miss what the camera does not see, and need depth that transparent and antialiased pictures do not have.
- A copy of the engine's renderer with a change: every update would have to bring it along.

## Invariants
- The engine's own tables are in use while no area light has shadows.
- An entry of a light names only layers that have been drawn.
- `net.rs` and `rays.wesl` have the same points.
- `MOST_LIGHTS` is the number that the interface names.
- A picture waits until all points of all lights are drawn.

## Known Limits
- A map knows only the first surface on its way. Light that passes behind something thin may be judged wrongly by one of the points; more points make that rarer.
- Glass and other see-through materials cast the shadow of their whole outline, as they do for all lights in the engine; only parts with less than a twentieth of full opacity cast none. The shadow is never coloured by them.
- Light that shines through a thin material from behind (`diffuse_transmission`) takes the shadow at the far side of the material. No tool of the editor sets this, and no test covers it.
- At most 16 area lights have shadows at once. More would leave too few points for each.
- The texture takes about 80 MB for one light, 250 MB for sixteen, and up to 430 MB while a picture is made. The engine needs 96 MB for the depth.

## Revisit Triggers
- The engine is updated. A test fails if its shaders have changed.
- The engine offers shadows of area lights, or room for own bindings in all materials.
- Rays by the graphics card become common in `wgpu`.

## Dependencies
- Bevy's shadows of point lights, tables of area lights and library of shaders.

## Related ADRs
None.
