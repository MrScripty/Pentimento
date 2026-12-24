# Sculpting performance at five million faces

Measured on 2026-12-23 on a 24-thread desktop that other builds kept busy (load average 14
for the engine, 48 for files). The surface is a sphere of 4,995,224 faces. Times are
milliseconds and cover the CPU only: no input latency, upload or drawing.

    export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
    cargo run -p sculpting --features bevy --release --example core_profile -- 5000000 3
    cargo test -p pentimento-scene --release --lib \
      --features sculpting,mesh_painting,mesh_editing,selection \
      -- --ignored --nocapture benchmark_large_sculpt_file

## Strokes

Medians over three strokes, with the slowest value in brackets. "Refining" adds detail under
the brush.

| Stroke | Vertices per dab | Press | Dab | Render meshes | Finish | Undo |
| --- | --- | --- | --- | --- | --- | --- |
| Push, small | 5,002 | 3.0 (7.9) | 3.2 (22) | 0.5 (6.4) | 3.7 (9.4) | 7.4 (33) |
| Smooth, small | 4,759 | 2.8 (8.2) | 3.1 (37) | 0.5 (4.0) | 3.0 (7.2) | 4.1 (5.9) |
| Grab, small | 5,006 | 0.2 (0.2) | 0.9 (4.9) | 0.4 (3.3) | 2.2 (2.5) | 3.0 (3.6) |
| Push, large | 130,101 | 27 (39) | 26 (45) | 2.1 (7.9) | 23 (27) | 24 (32) |
| Smooth, large | 123,591 | 24 (30) | 30 (60) | 2.5 (19) | 35 (35) | 24 (30) |
| Grab, large | 130,148 | 0.2 (0.2) | 12 (27) | 1.7 (8.0) | 11 (15) | 11 (28) |
| Push, refining | 9,947 | 24 (24) | 10 (31) | 0.5 (1.4) | 10 (27) | 10 (13) |

The tools added later, at load 16. Elastic grab reaches three radii, so its small brush
already moves many vertices.

| Stroke | Vertices per dab | Press | Dab | Render meshes | Finish | Undo |
| --- | --- | --- | --- | --- | --- | --- |
| Inflate, small | 5,000 | 4.6 (24) | 4.0 (23) | 0.4 (0.8) | 3.0 (8.0) | 3.4 (11) |
| Clay strips, small | 12,828 | 1.7 (1.7) | 3.4 (4.5) | 0.4 (0.5) | 2.4 (2.5) | 3.1 (3.2) |
| Mask, small | 15,022 | 0.7 (0.8) | 1.4 (2.1) | 0.4 (0.7) | 2.7 (3.0) | 3.2 (3.4) |
| Elastic grab, small | 45,392 | 0.2 (0.2) | 4.6 (15) | 0.7 (2.8) | 3.9 (4.4) | 4.7 (5.3) |
| Inflate, large | 130,079 | 29 (42) | 36 (54) | 1.6 (6.3) | 18 (24) | 14 (16) |
| Clay strips, large | 377,743 | 34 (47) | 41 (74) | 2.5 (7.0) | 17 (19) | 26 (48) |
| Mask, large | 391,052 | 10 (11) | 17 (27) | 1.8 (5.7) | 14 (17) | 15 (18) |

The engine before chunks were rewritten, on 5,013,120 faces with a brush that moved 16,000
vertices, at load 30: the first dab took 2,433, later dabs 62, the finish 28 to 172, and
undo 268.

## Everything around a stroke

| Step | Time |
| --- | --- |
| Enter: chunks, first history entry, render meshes | 814 + 90 + 33 |
| Enter again after leaving, object not edited | no rebuild |
| Leave: one mesh, fingerprint | 224 to 729, 92 |
| Save: capture on the main thread | 91 |
| Save: whole, on its own thread | 1,637 |
| Open: whole, mostly on its own thread | 1,464 |

The file has 27 MiB. A regular sphere compresses well; an irregular sculpt needs more.
The surface takes 306 MB in memory. The whole benchmark process takes 473 MB with the
render meshes still held.
