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

The tools added later, at load 18. Elastic grab reaches three radii, so its small brush
already moves many vertices. Clay strips was measured again, at load 13 over two strokes,
after its dabs moved closer together: a step of the cursor is now about three dabs.

| Stroke | Vertices per dab | Press | Dab | Render meshes | Finish | Undo |
| --- | --- | --- | --- | --- | --- | --- |
| Inflate, small | 5,000 | 4.9 (7.0) | 3.9 (9.3) | 0.4 (0.7) | 2.5 (2.5) | 3.1 (3.2) |
| Clay strips, small | 25,608 | 1.6 (1.6) | 4.1 (8.9) | 0.3 (0.4) | 2.4 (2.4) | 3.2 (3.2) |
| Mask, small | 15,022 | 0.9 (0.9) | 1.7 (2.6) | 0.5 (0.8) | 3.4 (3.6) | 3.9 (5.2) |
| Elastic grab, small | 45,392 | 0.1 (0.2) | 4.7 (6.5) | 0.6 (1.5) | 4.0 (4.0) | 5.0 (5.9) |
| Inflate, large | 130,079 | 22 (23) | 22 (27) | 1.0 (3.8) | 11 (13) | 12 (13) |
| Clay strips, large | 729,997 | 16 (16) | 44 (59) | 1.6 (4.4) | 17 (17) | 15 (15) |
| Mask, large | 391,052 | 7.5 (7.5) | 14 (21) | 1.3 (3.5) | 11 (12) | 13 (14) |

The engine before chunks were rewritten, on 5,013,120 faces with a brush that moved 16,000
vertices, at load 30: the first dab took 2,433, later dabs 62, the finish 28 to 172, and
undo 268.

## Operations

    cargo run -p sculpting --features bevy --release --example operations_profile -- 5000000

One run at load 12. A sphere of 1,247,688 faces is subdivided; all others start from the
result, with half of it masked. Computing runs in the background; installing and undoing
block the editor, which then also has to rebuild the changed render meshes.

| Operation | Faces after | Compute | Install | Undo |
| --- | --- | --- | --- | --- |
| Subdivide | 4,990,752 | 847 | 43 | |
| Mask: invert, blur, grow | 4,990,752 | 82, 170, 134 | 12 to 47 | 11 to 40 |
| Filter: smooth, sharpen, relax | 4,990,752 | 183, 228, 174 | 27 to 34 | 27 to 33 |
| Filter: inflate, noise | 4,990,752 | 81, 93 | 29, 32 | 26, 32 |
| Symmetrize | 4,990,866 | 1,548 | 46 | 40 |
| Reduce to half | 2,591,324 | 1,332 | 34 | 46 |
| Remesh to half | 2,495,488 | 1,970 | 26 | 41 |
| Remesh to the same | 4,988,880 | 2,952 | 41 | 48 |

The process never held more than 2.3 GB, with the history included.

## Remesh to quads

    cargo run -p sculpting --features bevy --example flow_profile -- noisy 5000000 20000 faces.ppm

Measured on 2026-12-24 at load 26, in the development profile, which optimizes this crate.
"Regular" is the share of vertices with four faces around them. The noisy shape is a stretched
sphere with relief of three sizes. The last argument writes a picture of the faces.

| Object | Faces before | Wanted | Made | Four-sided | Regular | Time in s |
| --- | --- | --- | --- | --- | --- | --- |
| Sphere | 998,000 | 20,000 | 20,040 | 99.0% | 98.3% | 2.3 |
| Noisy | 998,000 | 20,000 | 19,059 | 98.0% | 94.6% | 2.9 |
| Sphere | 4,995,224 | 20,000 | 20,041 | 99.0% | 98.1% | 4.4 |
| Noisy | 4,995,224 | 20,000 | 19,050 | 97.8% | 93.8% | 4.9 |
| Sphere | 4,995,224 | 100,000 | 99,984 | 99.5% | 99.2% | 9.9 |

The remesh runs in the background like the other operations. It takes longest if the faces
wanted are about as large as the roughness of the object: sharp edges too close to each other
are then given up in several attempts. 50,000 faces from a noisy shape of 297,024 took 17 s
at load 37.

## Levels

    cargo run -p sculpting --features bevy --example levels_profile -- 5000000 5

One run in the development profile, which optimizes this crate, at load 16 to 24. A sphere of
18,768 faces gets four more levels. Computing runs in the background, installing blocks the
editor.

| Change | Faces after | Compute | Install |
| --- | --- | --- | --- |
| Add the fifth level | 4,804,608 | 951 | 76 |
| Down one level, taking in a change of the whole surface | 1,201,152 | 449 | 30 |
| Down one level without a change | 1,201,152 | 334 | 62 |
| Down to the lowest level | 18,768 | 35 | 4 |
| Up from the fourth level to the fifth | 4,804,608 | 826 | 66 |
| Up from the lowest to the fifth, after changing the lowest | 4,804,608 | 810 | 67 |
| Delete the lower levels | 4,804,608 | 163 | 1 |

The heights of the fifth level over the lowest take 454. The process never held more than
2.2 GB, of which the history had up to 1.9 GB. A changed surface of this size takes up to
590 MB there, so its limit of 2 GB keeps only a few such steps.

## Painted height

    cargo test -p pentimento-scene --lib \
      --features wireframe,sculpting,mesh_painting,mesh_editing,atmosphere \
      -- --ignored --nocapture benchmark_painted_height

Set `PENTIMENTO_BENCH_SIDE=1` to paint an ordinary place of the sphere. Without it the brush is
at the pole, where the triangles are much smaller and one dab covers about 300,000 of them, five
times as many as elsewhere.

Measured on 2026-12-25 in the development profile, which optimizes the painting and sculpting
crates fully and this one mostly, on a sphere of 4,995,224 faces with a 4096 x 4096 texture. The
whole editor runs without a window, so uploading and drawing are not included. Old and new
programs ran one after the other, while other programs used 27 to 38 % of the processor and the
load was 10 to 25. One run each, so differences of a third mean nothing. Every pair is the time
before and after pressing, entering and leaving were made faster. "Longest" is the longest single
frame, "All" the time until the result is there.

| Step | Side | Pole |
| --- | --- | --- |
| Press the brush, height as light and shade | 593, now 40 | 404, now 211 |
| Press the brush, displaced (two strokes) | 421 and 429, now 56 and 43 | 469 and 481, now 279 and 279 |
| Longest frame of a stroke, light and shade | 72, now 60 | 152, now 304 |
| Longest frame of a stroke, displaced | 49 and 58, now 47 and 45 | 242 and 244, now 294 and 293 |
| Undo that stroke, displaced, longest | 201, now 28 | 108, now 119 |
| Enter Sculpt, displaced, longest | 1,205, now 20 | 970, now 24 |
| Enter Sculpt, displaced, all | 1,362, now 844 | 1,070, now 936 |
| A dab of sculpting, with the height shown | 34 to 38, now 8 to 9 | 48 to 56, now 39 to 45 |
| Leave Sculpt, longest | 3,098, now 84 | 2,620, now 71 |
| Leave Sculpt, all | 4,312, now 3,800 | 3,668, now 4,216 |

The new numbers for leaving are from a later run of the finished state, while other programs
used 49 and 39 % of the processor at a load of 19 to 27. That makes them look worse, not better.
A second run at the side gave a longest frame of 82.

During a stroke at the pole nothing became faster or slower. Four more pairs in alternation, at a
load of 24 to 31, had longest frames of 235 to 414 before and 256 to 482 now as light and shade,
and of 392 to 741 before and 377 to 698 now when displaced.

Pressing the brush now costs as much as any other dab, because nothing is left to do for the
press alone. At the pole that is most of 300 ms: the distances along the surface are worked out
from triangle to triangle, each from the ones before it, so more threads do not help, and any
shortcut would change the result.

While an object of more than 20,000 faces enters or leaves Sculpt it stays as it was, and
whatever is asked for meanwhile follows in order. Everything that needs the surface is made on a
thread: its asset, the texture layout, the normal map and the displaced pieces.

These still happen in one frame, with the longest frame in brackets: changing the amount (233 to
365), baking while sculpting (277 to 388), undoing that (306 to 522), the first stroke with its
storage (2,400 to 3,700) and changing the size of the texture (3,100 to 4,000). They were not
part of this work, and old and new are equal within the noise. The process never held more than
5.4 GB before and 5.3 GB now.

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
