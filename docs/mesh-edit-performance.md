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
| Open | 3,452 | 9, 1,724 | 23, 10,681 |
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
which 1.3 were there before. Twenty million faces were not measured: they need about 22 GB
by this measure.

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

Medians of five runs at load 15 to 17. "Polygons from triangles" was measured before several
threads shared that work.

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

- Memory. Opening asks for 350 bytes for each triangle, writing the object back for 60 bytes
  for each corner, and a new sculpted surface for 450 bytes for each face. If that is not
  free, the work is refused before it begins, with both amounts.
- One gigabyte of memory always stays free for the rest of the computer.
- The largest buffer of the graphics card (`max_buffer_size`), because Bevy keeps all
  vertices of an object in one buffer.
- Numbers of 32 bits: about 1.07 billion corners of polygons, or sculpted faces, in one
  object.
