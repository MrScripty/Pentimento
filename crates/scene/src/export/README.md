# crates/scene/src/export

## Purpose
Writes objects with their current textures for other programs.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | The export command: copies the scene, writes in the background, replaces files safely. |
| `glb.rs` | One binary glTF 2.0 file. |
| `wavefront.rs` | OBJ with its MTL and PNG files side by side. |
| `tests.rs` | Exported files are imported again and compared. |

## Problem
Painted and sculpted objects have to leave the editor as they look, without stopping it while large files are written.

## Constraints
- Existing files are replaced only if the user agreed to it.
- A sculpted object keeps its surface apart from its mesh until sculpting ends.

## Decision
The scene is copied on the main thread. Encoding and writing happen in the background, into a temporary file that is renamed once it is complete. An export with several files checks all names before it writes the first.

OBJ readers ignore the colour, roughness and metalness numbers of a material beside an image, so the images of an OBJ file contain them.

## Alternatives Rejected
- Writing on the main thread: textures of 4096 pixels and millions of triangles take seconds.

## Invariants
- A failed export leaves no partial file under the chosen name.
- Textures are written as shown, with paint and without lighting.

## Revisit Triggers
- Objects gain polygons, animation or parents.

## Dependencies
- `serde_json` and `png`.

## Related ADRs
None.
