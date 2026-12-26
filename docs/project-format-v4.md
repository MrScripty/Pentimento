# Project format v4

A project is one binary file: large arrays are stored as compressed blocks, and only the
small parts of the document are JSON. A project with layers that fill themselves is written
in [v5](project-format-v5.md), which is the same but for the number and for what it leaves
out. Every other project is written as v4, so that earlier editors can open it. The editor
also reads [v1](project-format-v1.md), [v2](project-directuv-v2.md) and
[v3](shared-uv-layers-v3.md), and writes v4 or v5 the next time such a project is saved.

New projects should use the extension `.pentimento`. A path ending in `.json` is accepted
too, so an older project can be saved in place. The contents decide how a file is read,
never its name.

## Layout

All numbers are little-endian. A file is a header, the arrays, a table with one entry for
each array, and the document as JSON.

| Offset | Size | Header field |
| --- | --- | --- |
| 0 | 8 | `89 50 4E 54 4D 0D 0A 1A` |
| 8 | 4 | Version, 4 or 5 |
| 12 | 4 | Number of arrays, at most 65,536 |
| 16 | 8 | Offset of the table |
| 24 | 8 | Length of the JSON, which follows the table |
| 32 | 8 | Length of the file |
| 40 | 32 | BLAKE3 hash of the table and the JSON |

| Offset | Size | Table field |
| --- | --- | --- |
| 0 | 8 | Offset of the array |
| 8 | 8 | Stored length |
| 16 | 8 | Unpacked length |
| 24 | 4 | Size of one element in bytes |
| 28 | 4 | Zero |
| 32 | 32 | BLAKE3 hash of the stored blocks followed by their lengths |

An array is cut into blocks of 1 MiB, or the next smaller multiple of its element size. It
starts with one `u32` per block: the stored length, with the top bit set if the block is
stored as it is. Any other block is zstd-compressed after its bytes were reordered by their
place within an element: first the lowest byte of every element, then the next, and so on.
Neighboring floats have equal high bytes, so this compresses them far better.

## Document

The JSON is the project document of v1 to v3. Wherever a field uses
`painting::pixel_codec`, it holds `{"blob": n}`, the number of an array in the table. New
arrays in layer, material or mesh documents need nothing but that codec; the container does
not know them. A JSON project file with `"version": 4` and plain arrays is valid as well,
which `project_file_as_json` uses for tests.

These things differ from v3:

- An object with a sculpted surface has `surface` instead of `mesh` and `sculpt`. The render
  mesh is derived from it on opening, so it is not stored twice.
- `surface` stores what cannot be derived, one chunk after the other: positions, normals,
  hard flags, mask, triangles, texture coordinates and the links between chunks. Texture
  coordinates are one per vertex plus a list of the corners which differ. The adjacency of
  the triangles is rebuilt and the surface validated on opening.
- An object that shows its painted height in another way than usual has `painted_height`:
  the view, the amount and whether more triangles may be shown. It is left out otherwise.
- An object whose own material is made of nodes has `material_graph`, a graph as in layers
  that fill themselves. It has to be the same everywhere on the object.
- A layer that says how it takes light has `shading`: how much of what is below it covers,
  and its properties, each as one number or as an array of texels. Properties that are as
  in an ordinary surface are left out, and so is `shading` in every other layer.
- A sculpted surface with detail levels has `surface.levels`: the lowest level, the offsets of
  each higher one from its smooth subdivision, their masks, and the number of each vertex of
  the chunks in the shown level. The numbering follows from the triangles of the lowest level
  and is part of the format, see `crates/sculpting/src/levels/README.md`. The field is absent
  without levels, so such files are as before.

Imported models use more of a material than its base color texture:

- `textures`, beside `objects`, lists every image that materials share. Each is stored once,
  with its size, format and pixels. `repeats` marks an image that continues beyond its edge.
- `more` in a material holds the numbers of its textures in that list (`color_texture`,
  `surface_texture`, `normal_texture`, `occlusion_texture`, `emissive_texture`), its
  `emissive` color and its `clearcoat` with the roughness of the coat.

Both are left out where they are not needed, so files without them are unchanged. At most
2,048 textures are read; they count toward the image bytes below. The project never refers to
the files that a model came from.

`look` holds the lights and the look of the scene, and is left out while both are those of a
new scene:

- `lights`, at most 64, each with an `id`, a name, its place and its settings.
- `surroundings`, if they are not the plain sky, and `panorama`, the file they came from. It
  is stored as an image of up to 4,096 by 2,048 pixels with a shared exponent, so the project
  opens on another computer. It counts toward the image bytes.
- `view`: exposure, tone mapping, lens, bloom and depth of field.

The sun, the air and the shading of corners stay in `lighting` and `ambient_occlusion`, as in
older versions. An editor without this field refuses a project that has it.

## Limits

| | v1 to v3 | v4 |
| --- | --- | --- |
| File, or JSON part | 64 MiB | 64 MiB of JSON |
| Vertices and triangles | 1,000,000 sculpt records, 250,000 render vertices | what fits into free memory |
| Pixels | 16,777,216 | 1,073,741,824 |
| Image bytes | 32 MiB | 2 GiB |
| Unpacked arrays | | the free memory; 4,194,304 arrays |

Every offset, length and count is checked against the file and these limits before memory is
allocated. A damaged file is refused with a message and changes nothing.

## Saving and opening

The document is captured on the main thread. If it is large, a thread of its own compresses
and writes it, or reads and checks it, while the editor keeps running and
`ProjectStateChanged` reports the operation. Only one runs at a time. Saving does not leave sculpt
mode, but it waits for the end of a stroke, and while a large object is read or written for
sculpting.

The new contents go to a temporary file beside the project, which replaces the old one only
when it is complete and synced. The editor remembers the length and hash of the file it last
read or wrote, not its bytes. If the file on disk has another hash, or changes during the
save, the save is refused and the file is left alone.
