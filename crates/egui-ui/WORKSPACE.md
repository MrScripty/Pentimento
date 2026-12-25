# Native brush workspace

The egui frontend has the arrangement of the Svelte workspace, and is compared with it
row by row in [README.md](README.md). It sends the same IPC commands and draws accepted
backend state.

**Evidence boundary:** the optional captures are UI-only CPU rasterizations of
actual egui output with fixture snapshots. They do not render a Bevy scene and
do not qualify the full native app, GPU or physical stylus.

## Layout

- Toolbar: File, Edit and View menus at the left, the modes in the middle, and depth
  view, camera reset and frame times at the right.
- Tool strip at the left: every tool of the mode from the renderer's catalog, grouped,
  with its hint and key.
- Options above the view: what the chosen tool offers, work on whole layers, and
  Undo/Redo. The line scrolls sideways on narrow windows.
- Dock at the right: foldable sections of the mode. It scrolls as a whole; long shelves
  and layer lists scroll by themselves.
- Graph of a material or mask below the object, with an edge that sets its height.
- Cards for operations and the gallery of materials at the upper right of the view, so
  that their result stays visible.

Layers are one list for canvases and objects, from the top down. They are moved by
dragging or with Alt and an arrow, and renamed in place with a double click or F2.
Active-stroke, projection-preview, conflict, modal and document lifecycle guards hold
the controls that the renderer would refuse. Sculpt stroke history is not advertised as
nondestructive authoring layers.

The layout follows concrete conventions from the official Krita manual:

- [Preset docker](https://docs.krita.org/en/reference_manual/dockers/brush_preset_docker.html):
  visible brush selection rather than a hidden chooser.
- [Layers docker](https://docs.krita.org/en/reference_manual/dockers/layers.html):
  compact stack, selected-layer controls, and an operations bar.

Only capabilities of Pentimento's contract are exposed. Brush samples are images
from the engine, and there are no sculpt layers.

## Verification

Run the CPU widget suite:

```sh
cargo test -p pentimento-egui-ui --lib --locked
```

The suite runs actual egui frames and pointer/key interactions, and finds controls by
their accessible names. It covers each section, 640×720, 800×900 and 1440×900 layouts,
disjoint capture regions, scrolling, keyboard ownership, typed numbers with
accepted-state reconciliation, owner locks, and views with 200 layers and 64 presets.
It asserts typed dispatch and accepted state, not a substitute layer engine.
Production native-controller/Scene tests are a separate integration gate.

Optional reproducible UI evidence uses the actual egui tessellation, clip
rectangles and font atlas with a small test-only CPU renderer:

```sh
PENTIMENTO_EGUI_EVIDENCE_DIR=/tmp/pentimento-egui-evidence \
  cargo test -p pentimento-egui-ui --lib capture_actual_egui_workspaces_when_requested
```

This writes PPM images of every mode, wide and narrow, outside the source checkout. The captures use deterministic fixture snapshots. The center is blank
because no Bevy scene is rendered. They are UI layout evidence, not screenshots
of a running Bevy app, physical GPU/stylus acceptance, or performance evidence.
The optional renderer adds no Cargo dependency and is excluded from release
builds. Keep generated images outside Git.
