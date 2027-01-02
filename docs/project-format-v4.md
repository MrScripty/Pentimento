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
| 12 | 4 | Number of arrays (`u32`) |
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

- A triangle mesh may have an `animation` alongside its `mesh`. It carries
  bind positions, optional rest normals, the `rig` and an optional `cursor`
  (clip and seconds). The displayed mesh must agree with the evaluated pose.
  A rig stores a bone hierarchy, optional inverse bind matrices, vertex joint
  and weight sets of four, shape deltas and clips. Tracks store increasing
  times and packed values. Cubic spline keys store the incoming derivative,
  value and outgoing derivative in order. Playback and the wall clock stay
  in the session. The [agent example](agent-api.md#rigging-and-animation)
  shows how to create and edit these records.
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

Both fields are optional. A texture index is a zero-based `u32`. The project contains
the images it uses and can reopen without the source model or image files.

`look` holds the lights and the look of the scene, and is left out while both are those of a
new scene:

- `lights`, each with an `id`, name, transform and settings. The optional
  `pictures` list holds the images that lights project. Lights share pictures
  by index. The optional `medium` describes water or haze.
- `surroundings`, if they are not the plain sky, and `panorama`, the file they came from. It
  is stored as an image of up to 4,096 by 2,048 pixels with a shared exponent, so the project
  opens on another computer.
- `view` stores exposure, tone mapping, lens, bloom, depth of field and, if it is open
  for some time, the seconds of the shutter.
- `render` holds the output dimensions, alpha setting, preferred renderer,
  paths per pixel, bounce depth and deterministic seed. An omitted profile
  uses the [default settings](agent-api.md#cpu-render-settings). Partial
  render buffers, output paths and progress are session state.

The sun, the air and the shading of corners stay in `lighting` and `ambient_occlusion`, as in
older versions. An editor without this field refuses a project that has it.

## Capacity and compatibility

There is no object count limit. Objects have stable project IDs. The
`object_counter` field tracks the last number used for selectable IDs such as
`object_257`. It is still a JSON integer and can now exceed the 32-bit range.
Both counters use unsigned 64-bit integers and reserve the maximum value.
Older editors may reject larger projects even though the v4 layout is unchanged.

The binary container has no separate quotas for texture count, combined image
bytes, painted pixels or metadata size. The array count and texture indices
must fit their fields. Each receiver can have one projection layer per canvas.
An unpainted receiver records its resolution without allocating an empty atlas
on open or duplication. Individual tools still have requirements for image
dimensions, mesh indices and device buffers.

The reader checks that the table and metadata fit the actual file, verifies
their hash and checks array ranges before decoding them. It budgets the index
and unpacked arrays against available memory when the system reports it.
Reading the same array twice counts twice. Rebuilding sculpt topology checks
the additional arrays for adjacency, texture corners and seams. The reader
then estimates the memory needed for editable polygons, the visible sculpt
mesh, paint planes and any mesh, animation or image buffers shared with
another revision. Temporary arrays used by successive objects can reuse
memory. The original scene stays open until the replacement is ready.
Estimates cannot guarantee allocations if another process consumes memory
or a graphics device has less room.

Standalone JSON input is limited to 64 MiB, including v4 and v5 JSON used by tools.
Versions 1–3 retain their older budgets of 1,000,000 geometry records,
16,777,216 editable pixels and 32 MiB of embedded images. The reader applies
no object count limit to these versions either.

## Saving and opening

Undo and redo history, active gestures, runtime entity handles and caches are
session-only. Live projection reopens paused.

The document is captured on the main thread. If it is large, a thread of its own compresses
and writes it, or reads and checks it, while the editor keeps running and
`ProjectStateChanged` reports the operation. Only one runs at a time. Saving does not leave sculpt
mode, but it waits for the end of a stroke, and while a large object is read or written for
sculpting.

The new contents go to a temporary file beside the project, which replaces the old one only
when it is complete and synced. The editor remembers the length and hash of the file it last
read or wrote, not its bytes. If the file on disk has another hash, or changes during the
save, the save is refused and the file is left alone.

An unfinished save starts with an interruption marker. The encoder replaces
it with the real header only after writing the arrays, table and document.
With the project lock held, a retry can reclaim that partial file. A completed
file left at the temporary path stays there for inspection. The error names
its location. Copy it to a new `.pentimento` path to inspect it and use
**Save As** to keep the current artwork separately.

## Try a headless round trip

The [Rust example](../crates/scene/examples/headless_project.rs) uses the public
scene and IPC crates. Run it twice from the workspace root with fresh absolute
paths. For example, on Linux or macOS use a temporary directory.

```sh
projects=$(mktemp -d)
cargo run --locked -p pentimento-scene --features selection --example headless_project -- "$projects/first.pentimento"
cargo run --locked -p pentimento-scene --features selection --example headless_project -- "$projects/first.pentimento" "$projects/revised.pentimento"
```

The first process creates 257 cubes and moves the last one to height 2.
The second finds it by selectable ID, moves it to height 4 and writes a new
project. Both wait for the project's completion message. The example covers
the files it creates. Other projects may require additional scene resources
and features, such as lighting or sculpting.
