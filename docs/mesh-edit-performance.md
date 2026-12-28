# Mesh editing performance at five million faces

Measured on 2026-12-24 on a 24-thread laptop that other builds kept busy, in the development
profile, which optimizes these crates. The object is a wavy grid of quads whose wires are not
near enough to be drawn. Times are milliseconds of the CPU only: no input latency, upload or
drawing by the graphics card.

    PENTIMENTO_SIDES="316 1000 2236" cargo test -p pentimento-scene --lib \
      --features wireframe,mesh_editing,mesh_painting,sculpting,atmosphere \
      -- --ignored --nocapture time_of_editing_large_objects

"Frame" is the longest that one frame was kept busy, which is what a user feels. "Shown" is
the time until the result is on the screen, with threads. One number means that both are the
same. "Before" is the editor that kept every change in one mesh; it did all work within the
frame and refused more than four million triangles.

| Step | 1 million, before | 1 million: frame, shown | 5 million: frame, shown |
| --- | --- | --- | --- |
| Open, until faces can be selected | | 31, 842 | 24, 3,607 |
| Open, until all is drawn | 3,452 | 31, 1,141 | 24, 4,997 |
| Pointer moves | 0 | 0 | 0 |
| Click a vertex | 22 | 1.5 | 3 |
| Move one vertex | 20 | 7 | 8 |
| Select one face | 96 | 1 | 2 |
| Extrude one face | 450 | 7 | 11 |
| Inset one face | | 7 | 12 |
| Undo a small step | | 5 | 9 |
| Select a box of 1% | | 0.3, 9 | 2, 28 |
| Move that box | | 1, 29 | 6, 72 |
| Select all | 38 | 0.2, 42 | 0.8, 196 |
| Move everything | 410 | 4, 205 | 10, 1,435 |
| Undo that | 205 | 1.3, 161 | 7, 1,061 |
| Leave after a change | 608 | 1.7, 141 | 17, 1,246 |

Conditions: before, load 15 to 20; now, one run each at load 13 to 14 with 18 to 21 GB of
memory available. "Before" had no number for five million, because it refused that object.

At five million faces the program held 3.9 GB with the object open and at most 5.5 GB, of
which 1.3 were there before.

"Open" was measured again on 2026-12-25, one run at load 25 to 30, after its work had been
divided between threads. Opening five million faces took 10,681 before that. All other rows
are from the first day. Small steps took up to 22 in the later run, on the busier machine.

Twenty million faces (`PENTIMENTO_SIDES=4472`), one run at load 20 to 39 with 47 GB of memory
available, in milliseconds. The program held 11.8 GB with the object open and at most 22.3 GB.

| Step | Frame | Shown |
| --- | --- | --- |
| Open | 213 | faces can be selected after 19,436, all are drawn after 27,065 |
| Click a vertex | 22 | 22 |
| Move one vertex | 14 | 14 |
| Select one face | 14 | 14 |
| Extrude one face | 43 | 43 |
| Undo that | 34 | 34 |
| Select a box of 1%, move it | 8, 28 | 134, 378 |
| Select all | 4 | 812 |
| Move everything | 118 | 7,717 |
| Leave after a change | 46 | 5,877 |

## Painted objects

    PENTIMENTO_SIDES=229 cargo test ... -- --ignored --nocapture time_of_editing_painted_objects

The object is an uneven, sculpted cube of five million quads with a seam at each edge, a
painted texture of 1024 texels and a live brick material with height. One face is extruded, so
four new ones need a place on the texture. The three lines are the same object as it can come
into the mode: with its polygons, as after leaving it before; as plain triangles, as after an
import; and from Sculpt, as a coarse cube that was divided twice there. The last two have
more faces, because a bent quad whose halves are not known stays two triangles.

Milliseconds, as a range of two runs at load 23 to 28 with 26 to 32% of the processor taken by
others and 48 GB of memory available. "Before" is one run at a similar load of an early build
of this work, which still used the tangents of the renderer and carried all paint anew.

| Step | With its polygons | From triangles | From Sculpt |
| --- | --- | --- | --- |
| Faces | 5,034,336 | 8,612,661 | 9,056,317 |
| Open, until faces can be selected | 753 to 839 | 2,897 to 2,957 | 2,979 to 3,423 |
| Open, until all is drawn | 1,673 to 1,900 | 4,523 to 4,571 | 4,575 to 4,861 |
| Extrude one face | 16 to 19 | 16 to 21 | 20 to 23 |
| Leave after that | 465 to 564 | 2,311 to 2,629 | 2,347 to 2,624 |
| Leave, before | 43,400 | 39,200 | |
| Longest frame while leaving | 32 to 38 | 29 to 33 | 38 to 54 |
| The same, before | 7,500 | 6,000 | |

The program held at most 8.9 to 9.0 GB. Before, 33.5 of the seconds for leaving went into
tangents of all corners, and the frame that showed the object made the search structure that
relief needs. Now:

- Only faces without texels get a place on the texture, and only their paint is moved. That
  took 1 ms, after a look at all faces of 0.3 to 0.5 s.
- Triangles, normals and tangents are drawn again where faces or their neighbours changed.
  This needs an asset that Edit mesh wrote. An object that comes from an import or from Sculpt
  has all of them made once, which is most of the 2.3 to 2.6 s of its first leaving.
- A thread makes the structure for paint and relief. The object is there in the meantime, but
  a live material and relief follow its new shape only 3.7 to 5.2 s later.

Eight threads are used at most. Twelve and sixteen gave no clear gain on this machine.

## Files

    PENTIMENTO_SIDES="1000 2236" PENTIMENTO_BENCH_FOLDER=/a/folder/with/room cargo test ... \
      -- --ignored --nocapture time_of_files_with_large_objects

One run each, at load 13 and 9, with 18 to 19 GB of memory available. The regular grid packs
unusually well, into 4 and 26 MB, so its projects are quicker to read and write than those
of a scan. "Frame" is the work in the frame of the command, in milliseconds; the frame that
takes over the result is not in it. "Done" is in seconds.

| Step | 1 million: frame, done | 5 million: frame, done |
| --- | --- | --- |
| Save | 11, 0.17 | 44, 0.75 |
| Export as .glb | 5, 0.13 | 28, 0.68 |
| Export as .obj | 4, 0.37 | 29, 1.16 |
| Open | 183, 0.18 | 0.1, 0.82 |
| Import from .glb | 0.1, 0.07 | 0.1, 0.37 |
| Import from .obj | 0.0, 0.37 | 0.0, 2.03 |

Small files are opened within a frame, so the smaller project here is, too. The program held
at most 1.6 and 7.4 GB.

## The modeling core

    cargo run --locked -p painting --example poly_mesh_profile -- 316 1000 2236

Medians of five runs at load 15 to 17. "Neighbours", "Search tree" and "Polygons from
triangles" were measured before several threads shared that work; the times above have it.

| Step | 99,856 faces | 1,000,000 | 4,999,696 |
| --- | --- | --- | --- |
| Extrude one face | 0.10 | 1.3 | 15 |
| Bevel one face | 0.16 | 0.6 | 2.1 |
| Loop cut across the object | 4.1 | 27 | 95 |
| Find the face at a ray | 0.01 | 0.01 | 0.02 |
| Bring the search tree up to date after an extrusion | 0.06 | 0.11 | 0.22 |
| Find an edge loop | 0.07 | 0.42 | 0.77 |
| Neighbours of all faces | 14 | 180 | 1,170 |
| Search tree of all faces | 4.6 | 83 | 443 |
| Polygons from triangles | 133 | 3,461 | 12,966 |
| Extrude all faces | 141 | 1,925 | 14,730 |
| Subdivide all faces | 459 | 6,284 | refused: not enough free memory |

## What limits the size

- Memory. Opening asks for 350 bytes for each triangle, writing the object back for 90 bytes
  for each corner, and a new sculpted surface for 450 bytes for each face. If that is not
  free, the work is refused before it begins, with both amounts.
- The memory check sets aside one eighth of free system memory, up to 1 GiB.
  On Linux, a smaller process or container budget also applies.
- The largest buffer of the graphics card (`max_buffer_size`), because Bevy keeps all
  vertices of an object in one buffer.
- A sculpted triangle needs three 32-bit corner indices. A 32-bit index count
  can describe at most 1,431,655,765 such faces. Memory and graphics buffer
  sizes can impose a smaller limit on an operation.

## A single face with many corners

A comb outline exposes two problems on large faces. A fan from the first
corner fills the cutouts, and testing every other corner for every new
triangle makes accurate clipping slow. OBJ and PLY now share the editor's
search for nearby corners. Import checks the polygon in double precision.
Editing preserves the triangle order used by saved meshes.

Run the following from the repository root to time both paths. Each tooth
adds four corners. Optional arguments after `--outlines` set the tooth counts.

```sh
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo +1.99.1 run --locked --release -p painting --example poly_mesh_profile -- --outlines
```

These are median CPU times across five runs on the 24-thread Linux laptop
on 2026-12-28. The measurements cover triangulation alone. The example
also checks the triangle count, winding and exact area of every outline.

| Corners in one face | Import (ms) | Edit (ms) |
| ---: | ---: | ---: |
| 2,052 | 0.48 | 0.31 |
| 8,196 | 2.59 | 1.68 |
| 32,772 | 14.93 | 10.49 |
| 65,540 | 40.89 | 31.51 |

In a separate comparison at 8,196 corners, the old editing path took
49.32 ms and the new one took 1.53 ms. The old importer switched to a
fan above 4,096 corners, so its results on the larger shapes would
represent different artwork. The [modeling acceptance test](../tests/agent/modeling.py)
imports a 4,100-corner face in both windings and exercises project storage
and export.
