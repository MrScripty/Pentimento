# crates/scene/src/export

## Purpose
Writes objects with their current textures for other programs.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | The export command: copies the scene, writes in the background, replaces files safely. |
| `shape.rs` | Objects that painted height displaces on screen: their surface as one mesh, and the normal map left for it. |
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

An object that is displaced by its painted height is written with the triangles on screen
unless the user chose its own geometry. Other programs light those triangles by their
normals, so the normal map is worked out anew and holds only what they do not show. It is
made for the tangents in the file. OBJ has no place for tangents; readers work out nearly
the same ones. The main thread only shares the shown pieces with the background, which
joins them. An object being sculpted has no such pieces, so its surface is moved again
from the same height.

OBJ readers ignore the colour, roughness and metalness numbers of a material beside an image, so the images of an OBJ file contain them.

## Alternatives Rejected
- The normal map as it is on screen, with displaced triangles: every slope counts twice.
- No normal map with displaced triangles: details finer than the triangles are lost.
- Writing on the main thread: textures of 4096 pixels and millions of triangles take seconds.

## Invariants
- A failed export leaves no partial file under the chosen name.
- Textures are written as shown, with paint and without lighting.
- Painted height is in the triangles or in the normal map, never in both.
- A displaced surface that is still being made is refused, not replaced by another shape.

## Revisit Triggers
- Objects gain polygons, animation or parents.

## Dependencies
- `serde_json` and `png`.

## Related ADRs
None.
