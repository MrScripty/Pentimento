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
