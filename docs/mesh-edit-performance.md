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
| Open | 3,452 | 9, 1,724 | 23, 12,873 |
| Pointer moves | 0 | 0 | 0 |
| Click a vertex | 22 | 1.5 | 7 |
| Move one vertex | 20 | 7 | 11 |
| Select one face | 96 | 1 | 3 |
| Extrude one face | 450 | 7 | 14 |
| Inset one face | | 7 | 15 |
| Undo a small step | | 5 | 11 |
| Select a box of 1% | | 0.3, 9 | 5, 101 |
| Move that box | | 1, 29 | (a) |
| Select all | 38 | 0.2, 42 | 3, 208 |
| Move everything | 410 | 4, 200 | 32, 2,112 |
| Undo that | 205 | 1.3, 161 | (a) |
| Leave after a change | 608 | 1.7, 141 | 15, 1,458 |

Conditions: before, load 15 to 20; one million, load 14 with 21 GB of memory available; five
million, load 11 with 18 GB available. (a) was not measured with the present way of
replacing groups, which came after the run at five million.

At five million faces the program held 3.0 GB with the object open and at most 5.0 GB, of
which the object itself takes 0.8.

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
