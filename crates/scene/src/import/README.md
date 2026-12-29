# crates/scene/src/import

## Purpose
Brings models of other programs into the scene as objects that can be painted, sculpted and saved like any other.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | Chooses the reader, finishes what it found, stands the model on the ground at a workable size. |
| `place.rs` | The import command: reads in the background, then adds everything in one step. |
| `source.rs` | Opens the model and the files it names, within its folder and the free memory. |
| `gltf_file.rs`, `accessor.rs`, `gltf_motion.rs` | glTF 2.0 scenes, typed buffer access, skins, shape keys and animation. |
| `obj.rs`, `mtl.rs` | Wavefront OBJ and its materials. |
| `stl.rs`, `ply.rs` | The two formats of 3D printing and scanning. |
| `text.rs` | Words and numbers of the text formats. |
| `polygon.rs` | Checks the scratch space for an OBJ or PLY face and uses the polygon editor’s triangulator. |
| `surface.rs` | Checks triangles, removes flat ones, makes missing normals, settles texture coordinates. |
| `textures.rs` | Decodes images into the channels that materials read. |
| `tests.rs`, `gltf_tests.rs` | Whole files through the real command, and glTF in detail. |

## Problem
Model files come from anywhere. They can be damaged, name files they should not, claim billions of elements, and differ in axes, units, layouts and materials. The rest of the editor expects finite indexed triangles with normals and few, valid textures.

## Constraints
- Files with millions of triangles must not stop the editor.
- A project must open without the files a model came from.
- Painting, sculpting, saving and tinting all change the assets of one object.

## Decision
Every reader only fills a `Draft`. The common steps run on it away from the scene. The finished `Model` is added at once, with a mesh and a material for each object. The parts of a hierarchy become separate objects at their place in the world. Mirrored or sheared parts are baked into their vertices, because an object's transform cannot express them.

A mesh uses 32-bit vertex and corner indices. Each independent part has its own
range. Only the memory estimate adds the costs of all parts, including every
placed copy of a shared mesh. OBJ relative indices also need to fit its signed
attribute numbers. PLY checks declared integer types, remaining bytes and
actual list lengths before growing the face buffers.

Texture coordinates stay as the file has them. Overlapping ones are replaced when an object is first painted, by `uv_layout`, together with its textures.

## Alternatives Rejected
- Bevy's glTF loader: it reads through the asset server without limits, spawns a hierarchy, and handles no other format.
- Keeping hierarchies: the scene has no parents, and transforms with shear cannot be edited with the handles.
- Unwrapping at import: it takes long for large models, and many are never painted.

## Invariants
- Nothing is allocated for a count that a file only claims.
- The size of a model is limited by free memory, by the largest buffer of the graphics card
  and by numbers of 32 bits, never by a fixed amount.
- Parts stay separate even when they share a material or the scene already has many objects.
- Only files inside the folder of the model are read.
- A failed import leaves the scene as it was.
- What could not be used is told to the user.

## Revisit Triggers
- Quads or other polygon information are kept, as remeshing and modeling need.
- Another format can preserve the skeletal clips and shape keys currently carried by glTF.
- glTF files with compressed geometry become common.

## Dependencies
- `gltf` for the structure of glTF files, `image` for textures, `rayon` for large models.

## Related ADRs
None.
