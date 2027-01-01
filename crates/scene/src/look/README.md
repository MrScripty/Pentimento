# crates/scene/src/look

## Purpose
Lights that the user places, the surroundings, the look of the camera, and undo in object mode.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | The look as the project keeps it, and the plugin. |
| `commands.rs` | Commands of the interface, their checks, and the state sent back. |
| `history.rs` | Undo and redo for objects, lights, materials and the look. |
| `copies.rs` | Duplicates objects and lights with their paint and sculpted surfaces. |
| `keys.rs` | Undo, redo, delete and duplicate from the keyboard. |
| `lights.rs` | Lights, their signs in the viewport, and choosing them there. |
| `area_shadows/` | Soft shadows of area lights. |
| `light_pattern/` | Caustics and pictures that spot and directional lights shine through. |
| `medium/` | Water or air between the camera and the objects, with particles. |
| `environment.rs` | Panoramas: reading, packing, and the cube that is seen behind the scene. |
| `reflections/` | Soft light and blurred reflections of a panorama. |
| `scattering/` | Light that spreads below surfaces and shines through thin parts. |
| `studio.rs` | Built-in studios, drawn as panoramas. |
| `surroundings.rs` | Brings sky, studio or panorama to the camera. |
| `rehearsal.rs` | Has other surroundings drawn out of sight first, so that no object is left out. |
| `view.rs` | Exposure, tone mapping, lens and bloom. |
| `watch.rs` | Tells work that follows the scene whether objects or lights changed. |
| `turntable.rs` | Turns the view or the lights. |
| `picture.rs` | Renders a picture of its own size to a file: .png as it is seen, .exr as linear light for grading. |
| `document.rs` | Lights and look in a project file. |
| `tests.rs`, `tests/` | Everything through the real commands, with save and open. |

## Problem
The renderer's components are neither what a user sets nor what a project should store. They also change for other reasons, such as paint that needs exact colors.

## Constraints
- A new scene and older projects look as they did before.
- Panoramas come from anywhere and can be very large.
- Making light from a panorama takes seconds on the processor and would stop the editor.
- Pictures must not contain handles, outlines or signs.
- Lamps in panoramas are small and thousands of times brighter than what is around them. Reflections made from few samples then show blotches.
- The engine leaves an object out for seconds while it prepares to draw it another way, as it must without the sky.

## Decision
`SceneLook` and `SceneLight` hold what the user set. Systems derive the renderer's components from them when they change. Studios are panoramas too, so there is one way to light a scene from all around. A panorama is packed into the project at a bounded size.

The light of a panorama is worked out on the processor, once, in the background. A texel of a reflection is a sum over the whole panorama. Only the peak of a sharp reflection, a few degrees wide, is made from samples, which are close together there. So the result does not depend on chance or on the graphics card, and pictures use the same. Turning the surroundings and their brightness are numbers that the renderer applies.

A tiny camera draws the scene with the surroundings that it does not have: once when the start is over, and before the sky comes or goes. The scene changes when nothing is left to prepare for that camera.

Undo keeps what a change replaced and exchanges it. A deleted object stays in the world but is disabled, so its paint, its sculpted surface and its material need no copy.

Baking painted height is a step too. It holds the geometry of the other side and the height that left the layers, so such steps are dropped, the oldest first, beyond 2 GiB. If the geometry was edited in another mode since, the step cannot be exchanged any more; it is dropped with a message and the steps before it still work.

## Alternatives Rejected
- Referring to the panorama's file: the project would look different on another computer.
- Taking pictures from the window: they would have its size, its handles and no transparency.
- The engine's own filter for reflections: it takes 32 samples for smooth surfaces, turned by chance for each texel, and works on every frame.
- One history for all modes: strokes have histories of their own with limits by memory.

## Invariants
- Nothing is sent to the interface before it asked, and nothing twice.
- Values are checked where they arrive, from the interface or a file.
- A project without `look` opens with the look of a new scene.
- Tone mapping is off while a canvas is painted.

## Revisit Triggers
- Bevy offers shadows of area lights, which would replace `area_shadows/`, or stable soft shadows of other lights.
- The scene gets more than one camera.

## Dependencies
- Bevy's `EnvironmentMapLight` for soft light and reflections. `reflections/lobe.rs` weighs directions as its `environment_filter.wesl` does, and the levels follow its lookup by roughness. `image` for panoramas, `png` for pictures.

## Related ADRs
None.
