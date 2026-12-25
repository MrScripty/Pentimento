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
| `environment.rs` | Panoramas: reading, packing, and the cubes the renderer needs. |
| `studio.rs` | Built-in studios, drawn as panoramas. |
| `surroundings.rs` | Brings sky, studio or panorama to the camera. |
| `view.rs` | Exposure, tone mapping, lens and bloom. |
| `turntable.rs` | Turns the view or the lights. |
| `picture.rs` | Renders a picture of its own size to a file. |
| `document.rs` | Lights and look in a project file. |
| `tests.rs` | Everything through the real commands, with save and open. |

## Problem
The renderer's components are neither what a user sets nor what a project should store. They also change for other reasons, such as paint that needs exact colors.

## Constraints
- A new scene and older projects look as they did before.
- Panoramas come from anywhere and can be very large.
- Making light from a panorama takes seconds on the processor and would stop the editor.
- Pictures must not contain handles, outlines or signs.

## Decision
`SceneLook` and `SceneLight` hold what the user set. Systems derive the renderer's components from them when they change. Studios are panoramas too, so there is one way to light a scene from all around. A panorama is packed into the project at a bounded size.

Undo keeps what a change replaced and exchanges it. A deleted object stays in the world but is disabled, so its paint, its sculpted surface and its material need no copy.

Baking painted height is a step too. It holds the geometry of the other side and the height that left the layers, so such steps are dropped, the oldest first, beyond 2 GiB. If the geometry was edited in another mode since, the step cannot be exchanged any more; it is dropped with a message and the steps before it still work.

## Alternatives Rejected
- Referring to the panorama's file: the project would look different on another computer.
- Taking pictures from the window: they would have its size, its handles and no transparency.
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
- Bevy's `GeneratedEnvironmentMapLight` for soft light and blurred reflections, `image` for panoramas, `png` for pictures.

## Related ADRs
None.
