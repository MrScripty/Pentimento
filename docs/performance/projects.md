# How long a project takes to open and to save, and how much memory it needs

A project holds how its materials are made, not the textures that come out of them (see
[the format](../project-format-v5.md)). This page tells what that brought for a large scene,
where the memory went before, and how to measure it.

## What is measured

`time_and_memory_of_a_project` in `crates/scene/src/project_cost.rs` opens a project with
the real editor and a real renderer, waits for its materials, and saves a copy twice: right
after opening, and once everything is there.

```
PROJECT_FILE=/path/scene.pentimento PROJECT_COPY=/path/copy.pentimento \
MALLOC_MMAP_THRESHOLD_=8388608 \
cargo test -p pentimento-scene --lib --features mesh_painting,mesh_editing,sculpting \
  time_and_memory -- --ignored --nocapture
```

`PROJECT_COPY` can be left out, and is overwritten without a question. `WGPU_ADAPTER_NAME`
chooses a graphics card. Memory is what the system counts for the program (`VmRSS`, and
`VmHWM` for the most), so memory of the graphics card is not in it.

At the end it autosaves twice, without a change and after one, and tells how long the
window waited for each.

The scene is a reef: 31 objects, 6.4 million triangles and 29 material layers, 26 of them
with 2048 x 2048 texels.

## Results

Measured on 26 December 2026 on an NVIDIA RTX 5090 (laptop) and an Intel Ultra 9 275HX with
24 cores, in the development profile. Other projects were compiling and drawing all the time,
so times are rough. Each column is one or two runs.

| | Before | A project from before, opened now | A new project |
| --- | ---: | ---: | ---: |
| Size of the file | 1231 MB | 1231 MB | 170 MB |
| Time to open | 83 to 120 s | 38 to 52 s | 12 s |
| All materials worked out after another | 341 s | 61 to 74 s | 78 s |
| Memory after opening | 17.9 GB | 6.1 GB | 2.9 GB |
| Most while opening | 18.3 GB | 7.3 GB | 3.1 GB |
| Most while materials fill in | 20.8 GB | 8.4 GB | 7.3 GB |
| Saving, once all is there | 20 s | 1.5 s | 3 s |
| Most while saving | 27.6 GB | 7.5 GB | 6.7 GB |
| At rest | 20.8 GB | 7.5 GB | 6.5 GB |

- The first save of a project from before turns it into a new one. It needed 7.6 GB.
- The aim was at most 8 GB. A new project keeps it while it opens, fills and is saved, but
  not while it renders a picture (8.4 GB in the application). One from before goes over it
  by up to 0.9 GB.
- "Before" was measured without a pause between frames, and frames waited for the card in
  memory. Up to about 2 GB of its numbers can come from that. In the application itself it
  took 20 GB after opening and 26 GB while saving.
- Without the setting of the C library described below, a new project needs up to 8.9 GB.
- The longest frame while opening is about 9 s for a new project and 25 to 32 s for one from
  before. The picture stands still meanwhile. About 6 of the 9 s are the making of shaders,
  which this measurement does at once and the application on the side.

Autosave, measured the same way on 29 December 2026 with the project from before. It runs
every two minutes:

| | The window waits | The rest, in the background |
| --- | ---: | ---: |
| Nothing changed | 0.3 s | 0.9 s |
| After an edit | 0.4 s | 4.1 s |

In the application itself, with the Svelte interface, one or two runs:

| | A project from before, opened now | A new project |
| --- | ---: | ---: |
| Time to open | 23 and 61 s | 15 s |
| All materials worked out after another | | 41 s |
| Most while opening | 7.9 GB | 4.3 GB |
| Most until all materials are confirmed | 8.8 GB | 7.7 GB |
| Most while saving a picture | 8.7 GB | 8.4 GB |
| Saving, and the most memory | 3 to 11 s, 8.9 GB | 8 s, 7.9 GB |

The scene shows about 5 seconds after the project is open, when the first shaders are made.
While a compiler was running, a third of the materials was there after a minute. Pictures
saved before and after differ no more than two pictures of the same session, in which water
and light move.

Of the 6.5 GB at rest, 1.5 GB are pictures of the objects, 1.2 GB the packed layers, and
0.65 GB the surfaces that brushes work on. The rest is the renderer, its driver, the
geometry, and what the C library keeps.

## Where the memory went

Before, the program used 18 to 20 GB for arrays of 6.9 GB:

| What | Now |
| --- | --- |
| The file and all of its arrays unpacked at once, next to the scene made of them | Nearly gone with the maps. |
| Layers, about 44 bytes for each texel of every object | Objects that nobody works on for a second **rest**: their numbers are packed without loss, and opened again by whoever looks at them. |
| Planes with the same number everywhere, such as an empty layer | Stored as that one number. |
| A second copy of the active layer, for brushes | Shared until the first stroke changes it. |
| Pictures of all objects, and a copy of each to find what changed | The pictures stay, because the renderer needs them. The copies rest with the object. |
| Freed blocks that the C library keeps | `launcher.sh` sets `MALLOC_MMAP_THRESHOLD_` to 8 MiB, so large blocks go back at once. |

`crates/painting/src/plane.rs` holds the numbers, `crates/scene/src/resting.rs` decides who
rests. The object that is chosen for painting never does, and a thread opens its paint and
gives its brushes their own pixels before the first stroke.

## What to keep in mind

- Whoever starts the program without `launcher.sh` and without that variable needs more
  memory. The program works the same.
- A lower threshold saves more, but gives and takes blocks all the time: with 1 MiB,
  sculpting dabs took about twice as long.
- Work on the graphics card is cut into pieces of a few milliseconds. When other programs
  keep the card busy, small pieces take as long as large ones; `live_gpu/pace.rs` no longer
  makes them smaller then.

## Joining a sculpt and reopening the project

On 27 December 2026, six paired runs on Linux used an Intel Core Ultra 9
275HX, Rust 1.99.1 and 12 Rayon workers. Each run used a fresh process.
The old and new executables alternated which went first. The fixture builds
a sphere with 4,995,224 triangles, saves it, opens it in a second scene,
compares the editable sculpt and tests 1,000 ray hits. The file was 27 MiB
in both versions.

| Median per process | Original join | With capacity reserved for split vertices and memory checks |
| --- | ---: | ---: |
| Join the chunks for display | 135.5 ms | 103.5 ms |
| Save | 827.5 ms | 824 ms |
| Open | 468.5 ms | 453.5 ms |
| Pick 1,000 times | 32 ms | 32 ms |
| Peak resident memory | 1,422,384 KiB | 1,380,802 KiB |

The join used to allocate space for the unique positions, then grow all the
attribute buffers when the first UV seam needed an extra vertex. It now
uses the counts already computed for the chunks. Joining took 24% less time
and peak resident memory fell by 40.6 MiB. Save times overlapped substantially.
These runs measured the join and workspace changes before the separate change
to interrupted write cleanup. They exclude the window and graphics driver.

Build once, then use the test executable printed by Cargo to measure the
process without the compiler. Repeat for each build.

```sh
cargo test --locked --profile ci -p painting -p sculpting -p pentimento-scene \
  -p pentimento-frontend-core -p pentimento-egui-ui -p pentimento-ipc \
  --lib --tests --all-features --no-run
BENCH_FACES=5000000 RAYON_NUM_THREADS=12 /usr/bin/time -v \
  "$SCENE_TEST" project::tests::benchmark_large_sculpt_file \
  --ignored --nocapture --test-threads=1
```

Set `SCENE_TEST` to the compiled unit test executable for `pentimento_scene`.

## Resting paint during project I/O

A 4096 × 4096 RGBA layer of 32-bit floats takes 256 MiB when expanded.
For a resting layer the project writer reuses the encoded blocks. The reader
checks each block, including its expanded length, before retaining the
compressed bytes. A subsequent edit can still expand the pixels. Solid layers
return to a single colour. Both v4 and v5 use the same array encoding.

The fixture starts with a solid transparent layer. The painted variant adds
a 32-texel-wide diagonal stroke. These measurements isolate one plane and the
file container, including replacement of the file on disk. Six paired Linux
runs per variant alternated the old and new implementation, with a fresh
process per run, Rust 1.99.1, the test profile and 12 Rayon workers.
Times show the median and the slowest run in parentheses, in milliseconds.

| Layer and operation | Expanded during I/O | Reused blocks |
| --- | ---: | ---: |
| Painted, save | 82.24 (88.72) | 12.83 (17.52) |
| Painted, open | 137.96 (155.39) | 5.77 (6.85) |
| Painted, resave | 80.45 (85.79) | 11.28 (19.90) |
| Solid, save | 56.19 (61.88) | 13.80 (19.78) |
| Solid, open | 122.46 (162.86) | 12.30 (13.02) |
| Solid, resave | 58.77 (66.86) | 18.60 (25.59) |

Worst process high-water marks across the three operations fell from about
338,000 KiB to 64,000 KiB for painted and 304,000 KiB to 64,000 KiB for
solid. Linux reports peak resident memory, rounded down here to thousands
of KiB. For the solid case the final resident memory following resave grew
from about 33,000 to 63,000 KiB as the allocator retained worker buffers.

The file sizes stayed at 141,505 and 14,226 bytes respectively. Reusing
the container layout increased the stored paint in memory from 110,477
to 140,335 bytes for this stroke. The solid colour still uses 16 bytes.
The fixture checks the second save has exactly the same file identity.

```sh
export RAYON_NUM_THREADS=12
cargo test --locked -p pentimento-scene --all-features --lib --config 'profile.test.package.pentimento-scene.debug=0' benchmark_packed_plane -- --ignored --test-threads=1 --nocapture
EVEN_ONLY=1 cargo test --locked -p pentimento-scene --all-features --lib --config 'profile.test.package.pentimento-scene.debug=0' benchmark_packed_plane -- --ignored --test-threads=1 --nocapture
```

## Idle animation timeline

The timeline used to collect and sort all key times and scan every bind
vertex before checking whether there was anything new to send. It now checks
the selection, project generation, relevant component versions, edit
availability and playback state first.

On Linux with a Core Ultra 9 275HX, an isolated timeline update for a stationary
selection with 1,048,576 bind vertices and 16,384 keys took the following
times. Three release runs of 100 updates per version alternated which build
went first. Each used an initial untimed update and checked that subsequent
updates sent no duplicate messages.

| Timeline update | Median of run medians | Slowest observed |
| --- | ---: | ---: |
| Rebuild before checking | 2.073 ms | 3.488 ms |
| Check inputs before rebuilding | 302 ns | 2.54 µs |

This measures the idle publication step only. Posing, rendering and drawing
the editor are outside the timed region.

```sh
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo test --release --locked -p pentimento-scene --features agent --lib idle_timeline_cost -- --ignored --nocapture
```
