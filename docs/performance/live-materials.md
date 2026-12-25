# How fast a changed material shows

A material layer fills itself from a graph of nodes. When one of its settings changes,
every texel can change. This page tells how long that takes, how it is measured, and
where the time went before.

The aim was: from a changed setting to the visible result ten times sooner than before,
for Wood, Ceramic tiles, Marble and Mossy rock at 2048 × 2048 texels on an object of
99,000 triangles, without stutter of the interface.

## What is measured

`crates/scene/src/live_latency.rs` runs the real systems with a real renderer. It sends
the same commands as an interface and lets a frame begin every sixtieth of a second.

| Column | Meaning |
|--------|---------|
| visible | From the command to the end of the first frame after which nothing changes any more that can be seen: two steps of 255, but for 0.4 % of the texels looked at. A coarse or old picture does not count. |
| settled | Until the processor has confirmed the numbers that are kept. Before, this was the same moment. |
| longest frame | The work of the main thread in the longest frame on the way, with everything else a frame does. `idle` is the same for a frame in which nothing happens. |
| pictures a second | Different pictures shown while a setting is dragged for two seconds, with a new value in every frame. |

Frames are counted as the application runs them. The clock starts with the command at the
beginning of a frame, a new frame begins every sixtieth of a second, and it stops at the
end of the first frame that shows the result. The application waits for the screen
(AutoVsync), so at 60 Hz it does the same. Times therefore come in steps of about 17 ms.
What the screen needs to light up is not in them.

The cases: `all_settings` changes every number of the material by 7 %, `early_setting`
the one that most nodes depend on, `late_setting` the one that fewest depend on. A change
too small to be seen has no time until it shows; such cells are empty.

`created` includes measuring the object for the first time and binding the textures.

## Running it

```
cargo test -p pentimento-scene --lib \
  --features mesh_painting,selection live_latency -- --ignored --nocapture --test-threads 1
```

It uses several gigabytes of memory and wants an idle machine. `WGPU_ADAPTER_NAME`
chooses a graphics card, `LIVE_WITHOUT_CARD=1` leaves the work to the processor, and
`LIVE_TEXELS`, `LIVE_SECTORS`, `LIVE_REPEATS` and `LIVE_MATERIALS` make it smaller.

For a comparison, build both versions first, and run them in turns.

## Results

Measured on 24 and 25 December 2026 on an NVIDIA RTX 5090 (laptop) and an Intel Ultra 9
275HX with 24 cores, in the development profile, at 2048 × 2048 texels and 99,000 triangles.
A pair is a run of the old version followed at once by one of the new version. Each number
is the median of four changes in one run.

The machine was in shared use, with compilers of other projects running. A pair counts if
other programs took less than 35 % of the processor on average in both runs, and about the
same in both. Few pairs were left; how many each number rests on stands with it.

### The present state: one pair each

Wood and Ceramic tiles, other programs at 29 to 33 %:

| | all settings | one early setting | pictures a second while dragging | worst frame while dragging |
|---|---|---|---|---|
| Wood | 661 → 91 ms (7.3 times faster) | 684 → 92 ms (7.5) | 1.4 → 8.8 | 224 → 18 ms |
| Ceramic tiles | 754 → 104 ms (7.2) | 834 → 54 ms (15) | 1.2 → 18 | 242 → 15 ms |

**The aim is missed for Wood, and for Ceramic tiles when all settings change.** Ceramic
tiles reach it when one early setting changes.

After these runs, colours came to be converted for display without branches. That step is
**not measured**: in the half hour set aside for it, the processor was never free enough.

The time now depends on the load. In runs of Wood that do not count, with other programs
at 36 to 48 %, all settings took 93, 121 and 139 ms, and 714 to 996 ms with the old version.

### The first version: two pairs each

All four materials, before the textures were drawn in one pass (commit aa941e9). Runs in
the order old, new, old, new; the processor was used at 31 to 35 % before each began, and
no compiler ran. Both results are given:

| | all settings | one early setting | worst frame while dragging |
|---|---|---|---|
| Wood | 668, 688 → 122, 122 ms (5.6 times faster) | 667, 674 → 123, 121 ms (5.5) | 216, 208 → 253, 136 ms |
| Ceramic tiles | 806, 817 → 137, 138 ms (5.9) | 788, 814 → 87, 87 ms (9.2) | 201, 222 → 147, 150 ms |
| Marble | 1472, 1466 → 87, 87 ms (17) | 1460, 1474 → 88, 88 ms (17) | 150, 126 → 134, 123 ms |
| Mossy rock | 2002, 2024 → 154, 138 ms (14) | 2015, 2015 → 107, 122 ms (18) | 195, 281 → 11, 162 ms |

The long frames in this version came from copies of the whole document on the main thread,
which are gone.

### One pair from before the last changes

Mossy rock was measured before the relief kept its triangles from row to row. One pair, at
a load of 9 to 11:

| | all settings | one early setting | pictures a second while dragging | worst frame while dragging |
|---|---|---|---|---|
| Mossy rock | 2057 → 106 ms (19 times faster) | 1880 → 104 ms (18) | 0.5 → 10 | 201 → 13 ms |

### A disturbed pair

Marble, in the same state as Mossy rock. Other work began during the run of the new
version, and the load rose from 9 to 23, so these are rough numbers:

| | all settings | one early setting | pictures a second while dragging | worst frame while dragging |
|---|---|---|---|---|
| Marble | 1638 → 130 ms (13) | 1675 → 110 ms (15) | 0.5 → 9.3 | 147 → 50 ms |

### Other findings from these runs

- A change can mean measuring the surface again, such as occlusion with new settings. That
  was the slowest change of Ceramic tiles, 2718 → 175 ms, and of Mossy rock, 4237 → 173 ms.
- The numbers that are kept settle later than before: 661 → 927 ms for Wood, 754 → 1096 ms
  for Ceramic tiles, 2057 → 2417 ms for Mossy rock. That includes the 0.4 seconds of rest,
  and the picture that shows meanwhile is already right.
- The longest frame on the way to a result went from 160 to 183 ms down to 8 to 15 ms
  (without Marble). The median frame while dragging grew from 3.5 to 4.2 ms to 5.4 to 5.8 ms.
- Binding the first textures of an object still happens on the main thread, once. The
  benchmark does not time that frame by itself.
- The benchmark needs 1.7 to 1.9 GB, before 1.7.
- The speed on Intel graphics and without any card was not measured, only that the results
  are right.

### Where the time goes now

Time marks of one change of Wood, from before the relief kept its triangles, when the
result took 104 to 109 ms:

| Step | Time |
|------|-----:|
| The card works | 17 ms |
| Its numbers are laid into the layer | 10 ms |
| The textures are drawn on the processor | 73 ms |
| Until the next frame begins, and the exchange | 4 to 8 ms |

There are no later marks. Drawing should now take about 55 to 60 ms, by the difference of
the results. Samples of the running program (three runs, 560 samples of drawing threads)
split it so: normals of the relief 34 %, colours for display 29 %, packing the normals 12 %,
composing the layers 16 %, the rest material and copying.

### The next step

The card could draw the textures as well, instead of giving its numbers back first. **An
estimate, not a measurement:** a result would then show after three to four frames, 50 to
70 ms, about 10 times sooner than at first for Wood and more for the others. It needs
every way of blending, the relief and the material maps as shaders, each with tests against
the processor. What shows could differ in the last bit until the processor has confirmed
it.

## How it works now

1. The compiled graph is written as plain numbers and evaluated by fixed shaders on the
   graphics card, in pieces of a few milliseconds (`crates/scene/src/live_gpu`).
   Properties of the surface stay in the card's memory. Occlusion, thickness and shadows
   are found there too, by following rays.
2. Only channels that a change reaches are worked out.
3. A worker thread composes the layers and draws the textures. The main thread only
   exchanges them; it does not touch the texels.
   All textures of a few rows are drawn together, straight into memory that the card
   reads.
4. When the settings have rested for 0.4 seconds, the processor works the layer out again.
   Its numbers are the ones that stay, so bakes, merges and exports are the same on every
   machine. It takes at most eight threads, so that frames keep their time.
   Saving waits up to five seconds for these numbers. A project saved later than that, or
   while sculpting, can hold the card's; they are worked out again when it is opened.

Without a suitable card everything runs on the processor as before, on more of its cores.

## How alike the card's result is

The tests in `live_gpu` compare every node with several settings, every mask and all
twelve built-in materials. The tolerance is 0.002 of the range of a channel, which is half
a step of a picture with 8 bits. Up to 0.2 % of the texels may differ more: on the border
between two pieces of a pattern, the last bit decides for one side.

Found on an NVIDIA RTX 5090 (laptop) and on Intel graphics (Arrow Lake):

- the twelve materials differ by at most 0.00022, with no texel beyond the tolerance;
- of 336 graphs of single nodes, the worst has 0.10 % of its texels beyond it (Checker);
- a measurement by rays has at most 0.012 % of its texels off by more than one ray of 64.
