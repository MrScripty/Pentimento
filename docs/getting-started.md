# Running Pentimento from source

The launcher defaults to egui. All four frontends share the Rust scene engine.
The tested desktop platform is Linux x86-64. The [release workflow](releases.md)
also targets Windows x86-64 and Apple silicon Macs. Check the release notes
for evidence from each operating system.

## Prerequisites

Install stable Rust with rustup. On Ubuntu the native tools need these packages.

```sh
sudo apt-get update
sudo apt-get install -y libasound2-dev libudev-dev libwayland-dev libxkbcommon-dev libx11-dev libfontconfig1-dev zenity pkg-config
```

For egui, run `./launcher.sh --run` from the repository root. For Dioxus,
use `./launcher.sh --run --frontend dioxus`. Neither build needs Node or
a browser runtime. Running the editor needs a display and graphics support.
The [agent CLI](agent-api.md) and reusable session run headlessly.

## Arrange a scene in egui

1. In **Object** mode press **Shift+A** over the viewport to add a primitive.
   Press **Ctrl+F** (**⌘F** on macOS) to focus **Objects** in the right dock.
2. Type part of a name or ID, in any letter case. **Enter** selects the first
   match. IDs distinguish parts with identical names. **Select matches**
   selects every result, including rows outside the visible list.
3. Click a row to select it, or Shift-click to add or remove it from the
   selection. Double-click a row to frame it. Click its eye to hide or show it.
   Hidden parts remain searchable.
4. Select one object to edit its name. Press **Enter** to commit the name.
   Drag an axis value or click it, type a number and press **Enter**. Position
   is in metres. Rotation uses XYZ Euler angles in degrees. Scale factors
   must be nonzero and can be negative to mirror an axis.
5. **Apply transform** commits the whole transform as one undo step.
   **Revert** restores the fields from the object. Unapplied values are drafts.
   Apply them before changing the selection, leaving the panel or saving.

## Animate a part in egui

Select a triangle mesh in Object mode. Open **Animation** with **Ctrl+K**
(**⌘K** on macOS). For a first clip, add a root joint at the suggested
center and press **Set key** at zero seconds. Set **Time (s)** to 1, enter
a higher Y value for **Position (m)** and press **Set key** again. Press
**Play** to see the movement. **Rest pose** returns to the bind shape.

- Click or drag on the ruler to scrub. Green diamonds show keys on the
  selected channel. Small grey diamonds show times keyed elsewhere. Hold
  Shift to skip snapping. Left and Right step through keys on the focused
  ruler. You can enter an exact time beyond the end to extend a clip.
- In **Key timing**, choose one channel or all channels with keys at that
  time. Set **To (s)** to move or copy keys. Occupied destinations disable
  the affected actions. Delete affects only the chosen scope.
- In **Clip settings**, enter a new name to copy or rename a take. Change
  **Length (s)** and press **Retime clip** to stretch the entire motion.
  To start a fresh take, choose **New clip…** in the clip menu.
- With a channel selected, open **Curve** and choose Step, Linear or
  Cubic. On a cubic key, enter incoming and outgoing speeds per second
  and press **Apply tangents**. **Link tangents** matches both sides.
  **Smooth curve** adjusts the whole channel for translation, scale or
  shape weights. Undo restores the earlier speeds.
- Use **Rig and shapes** for child joints and soft displacements. Joint
  positions use local metres and rotations use XYZW quaternions. **Freeze
  pose** removes the rig and clips and keeps the visible mesh. Save an
  editable project before freezing or use undo to restore the rig.
- With at least two joints, pause playback and open **Skin weights**.
  Choose **From joint** (blue) and **To joint** (amber). Move **Region**
  to the bind position you want to adjust and change **Reach (m)** to
  size the green outline. **Hardness** sets how far the full **Amount**
  applies before it fades. Check the affected vertex count. Press
  **Transfer weights** to redistribute influence across all clips.
  Undo reverses the transfer. Closing the section hides the guides.

In **Play together**, choose clips for other visible objects. **Use active
clips** picks the clips already in use. Play or drag the ruler to move those
actors together. Shorter clips hold their last pose. Undo restores the
previous poses in one step. These choices last until you change selection.

Pause playback and choose **Render frames…** in egui. The selected clip,
the actors chosen for preview and moving lights animate. Other objects hold
their current poses by default.
Expand **Other objects** to choose a clip for each visible actor or choose
**Use active clips** to include every actor with an active clip. **Hold all
poses** resets those choices. All clips use the same clock.

Set the start time, frame rate and count. The default is 24 fps through
the last key of the longest chosen clip. Enter a frame count to render a
shorter or longer range. **Through last key** restores the automatic count.
Type an absolute name like `/tmp/lift.png` or choose a path with **Browse…**,
then click **Render frames**. The CPU path tracer writes `lift-000001.png`,
`lift-000002.png` and so on. Choose `.exr` for linear light. You can stop
before publication and adjust settings without changing the project.

The [animation API](agent-api.md#rigging-and-animation) uses the same edits.
Use GLB to exchange animated meshes with other tools. The file holds the rest
pose and every clip, wherever the timeline stands.

Procedural materials are worked out on the rest pose, so their patterns move
with the surface. After **Freeze pose** they fit the frozen shape instead. Bake
a layer first to keep its pattern as it is.

## Save a still image in egui

Choose **Viewport** or **Path tracer** under **Picture** on the
[Render page](render-page.md), which also shows the scene path traced while you work. Use **File → Save
picture...** to set the output dimensions and choose an absolute destination.
PNG includes the display tone curve. EXR stores linear light. The viewport
checks the graphics device's texture and copy buffer limits. If a large
image exceeds them, use the CPU path tracer. Either renderer keeps the
size and background setting in the project.

### What the path tracer follows

- Every surface reflects its surroundings, as strongly as its **Reflections**
  and its roughness say. Rough metal keeps its brightness. Lamps with a size
  show in polished surfaces.
- Light spreads below the surface of skin and wax with the same reach as in
  the viewport. It enters where a ray through the object meets the surface, so
  it glows through thin parts and stops at gaps. Transparent surfaces have none.
- Leaves show the light on their other side in their own colour. A closed shape
  with such a surface is lit from its inside, which is darker than an open sheet.
- Water and haze lie before what the camera sees, also in mirrors and through
  glass. As in the viewport, they take nothing from the light of a lamp.
- The ground receives light and shadows while it is switched on. Pictures with a
  clear background leave it out.
- Canvases show their paint as it is. They have no shadows and no reflections.

More **Samples** reduce noise. **Noise reduction** is on from the start and takes
out most of what is left by averaging light over parts of the same surface that
look alike. Textures and edges stay. Light from fog and smoke is cleaned by itself. With few samples, faint shadows, light
patterns and rough reflections lose detail. More samples bring it back, as the
less the paths of a pixel differ, the less it changes. Allow one bounce for
reflections and at least two for glass.

The editor checks an existing destination before rendering. If you approved
replacement and another program changed the contents while it was drawing,
the save stops. Review the file before retrying or choose another name.

## Browser hosts

Install Node.js 22.12 or newer. For CEF, install `cmake`, `ninja-build`,
`libgtk-3-dev` and `libxkbcommon-x11-0` on Ubuntu. Run the following
commands at the repository root.

```sh
npm ci
./launcher.sh --run --frontend cef
```

The launcher builds the host and helper together, verifies the installed
distribution and starts the editor with Chromium sandboxing. Linux needs
working unprivileged user namespaces or a correctly installed system sandbox.
Use the distribution selected by Cargo.lock. If the launcher reports a
mismatch, unset `CEF_PATH` and rebuild. See [runtime verification](../tests/native/README.md).

For Electron or the standalone [browser build](releases.md#web-distribution),
`./launcher.sh --install` installs the locked npm packages, Electron runtime,
WASM target and matching wasm-bindgen CLI. Install system packages separately.

```sh
./launcher.sh --install
./launcher.sh --run --frontend electron
npm run build:web
```

## Builds and checks

```sh
./launcher.sh --build --frontend egui
./launcher.sh --run-built --frontend egui
./launcher.sh --build-release --frontend egui
./launcher.sh --run-release --frontend egui
```

The launcher keeps separate native binaries named `pentimento-egui`,
`pentimento-dioxus` and `pentimento-cef` under the Cargo output directory.
`--run` builds and launches. `--run-built` requires an existing development
binary and `--run-release` requires a release build. Use `--release-smoke`
for a short startup check. See `./launcher.sh --help` for all options.

Development, test and smoke actions isolate state in `.launcher-state/`.
Set `PENTIMENTO_LAUNCHER_STATE_ROOT` to choose another location or
`PENTIMENTO_LAUNCHER_ISOLATE_STATE=0` to use host state.

Keep the root Cargo and npm lockfiles and `src-electron/package-lock.json`
tracked. Review dependency and lockfile changes together. See
[dependency provenance](cargo-lock-baseline.md).

Run `./scripts/test-paint-sculpt-tools.sh --engine-only` to test the Rust
engine without installing browser runtimes. After the full install,
`./launcher.sh --test` checks the interfaces and shared contracts as well.
[Native qualification](../tests/native/README.md) exercises real input and
checks the rendered artwork.
