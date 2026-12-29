# Paint and sculpt integration qualification

[egui is the primary editor](adr/ADR-001-active-frontends-and-contract-ownership.md).
Use the [engine checks](ci.md) for command behavior. The browser and CEF
sections below exercise the Svelte controls and the native browser boundary.
The [editor round trip](../tests/agent/desktop_roundtrip.py) compares artwork,
camera changes, rendered output and screenshots across all four hosts.

## Scope and lineage

The editor uses the current input normal for live sculpt strokes and complete
snapshots for undo, redo and cancellation. Historical packet replay remains
unqualified. The [history reconstruction](sculpt-history-dot-reconstruction.md)
records the original branch, contributions and differences. Use results from
the checkout under test for release decisions.

## Repeatable engine and frontend gates

```sh
./scripts/test-paint-sculpt-tools.sh --engine-only
./scripts/test-paint-sculpt-tools.sh --frontend-only
```

The [CI guide](ci.md) lists the engine coverage, build profile and trigger
rules. The frontend command checks module guides, accessibility, Svelte
and Electron types, Rust and JavaScript IPC fixtures, interface behavior
and a production Svelte build. See [setup](getting-started.md) for dependencies
and [the CEF tests](../tests/native/README.md) for runtime requirements.

## Desktop project round trip

Use Linux with Xvfb, Xauth, xdotool, dbus-run-session, Zenity and a Vulkan
driver. A private Python environment needs Pillow and python-xlib. Build the
desired hosts first. Keep native executables at separate paths when switching
Cargo features. The CEF executable, helper and runtime must stay together.
For Electron, build the shell and its matching UI and WASM. The test starts
a fresh X server and isolated project directories.

### Focused egui checks

Set `AGENT` and `EGUI` to the two executable paths. Use a new evidence
directory on each run. These tests use desktop input, screenshots and
separate processes to inspect and continue the saved projects.

```sh
python3 -B tests/agent/egui_objects.py "$AGENT" --egui "$EGUI" \
  --evidence "$NEW_DIRECTORY/objects"
python3 -B tests/agent/egui_tools.py "$AGENT" --egui "$EGUI" \
  --evidence "$NEW_DIRECTORY/tools"
python3 -B tests/agent/egui_animation.py "$AGENT" --egui "$EGUI" \
  --evidence "$NEW_DIRECTORY/animation"
```

- Objects starts with a grid of 256 coloured tiles. In egui, add a sphere
  with Shift+A, find it by ID, rename, move, rotate, scale and hide it.
  Save and close, reopen and edit the sphere in a fresh process. Check every
  object and mesh with the agent after each save.
- Tools selects the sphere in the sample scene and queues complete sculpt
  and paint gestures between frames. Check undo and redo in both modes,
  save and open headlessly. Verify the exported paint, render the sculpture
  and edit a layer. Save and verify the result in another process.

- Animation renders 25 frames with two actors in egui and compares them
  byte for byte with the agent. Holding one actor still must change the picture.
  Preview skin weights, transfer them and undo and redo the change. Edit a
  joint, copy a key and retime a second take. Save, close and check the tracks,
  weights, posed mesh and GLB round trip in fresh processes.

### Project, camera and render

```sh
python3 -B tests/agent/desktop_roundtrip.py "$AGENT" \
  --egui "$EGUI" --dioxus "$DIOXUS" --cef "$CEF" \
  --electron "$(node src-electron/check-runtime.cjs)" \
  --scale 1.25 --startup --batch --close --evidence "$NEW_DIRECTORY"
```

Omit individual hosts for a focused run. Use `--scale` with 1, 1.25, 1.5 or 2
to keep a 1920 × 1080 logical viewport across device scales. For software
rendering, set `PENTIMENTO_CEF_RENDERING=software`, `WGPU_BACKEND=vulkan`
and `LIBGL_ALWAYS_SOFTWARE=1` with Mesa’s Vulkan driver installed.

The agent creates an animated project. Each host switches into depth view,
restores color, opens the project, moves the camera, saves it and renders a
picture. The native checks can also open a Unicode path at launch, deliver
whole shortcut chords between frames, decline a close with unsaved edits
and close after saving. Electron uses Chromium input and download events.
The agent checks the complete reported scene and geometry, compares each
path-traced PNG byte for byte, changes the pose, undoes and redoes that edit,
saves and exports a GLB.

The output includes screenshots and `comparison.json`. Each region records
the largest of the three mean absolute channel differences on a 0–255
scale. The viewport must stay below 3, the toolbar and dock below 8.
Inspect the captures for small defects that averages can hide. The native
depth test also checks the button color, label contrast and rendered pixels.

## Browser-rendered control gate

On a permitted Linux host with Node 22+, repository npm dependencies and an
installed Chromium executable:

```sh
npm run dev -- --host 127.0.0.1 --port 5187
# In another shell, from this checkout:
CHROMIUM_PATH=/usr/bin/chromium \
PENTIMENTO_EVIDENCE_DIR=/tmp/pentimento-brush-evidence \
  npm run test:ui:browser
```

This launches and inspects the actual Svelte controls, captures JPEG quality 85,
and verifies emitted commands with a mocked IPC bridge. It covers numeric input,
color, presets, erase/undo, live/apply, all sculpt tools, falloff, backend snapshots,
mode remounting, keyboard capture, layout regions and narrow windows. Sculpt
history cases cover authoritative undo/redo availability, transaction lockout and
history-limit notices. These browser cases are distinct from real engine history.
For engine-backed browser coverage, run the [WASM workflow](../tests/agent/browser_roundtrip.py)
after building the [web distribution](releases.md#web-distribution).

## Native CEF gate

Follow the [CEF runtime checks](../tests/native/README.md) before running the
[automated workflow](../.github/workflows/native-cef-qualification.yml).
It exercises the real Linux window through X11, checks renderer isolation
and measures the artwork during strokes, cancellation, undo and redo.
Keep the source revision, runtime versions, display scale, driver, checks,
screenshots and failure logs together. For interactive inspection use
`./launcher.sh --run --frontend cef`. Include these additional cases.

1. Create a source canvas and UV sphere. Paint distinct asymmetric color marks
   in all four quadrants. Apply once and inspect UV orientation. Include front
   and rear objects, a non-UV object, and front/back/no-culling materials.
   Culled faces must neither receive paint nor occlude visible eligible surfaces.
2. Enable live projection. Draw at least two new strokes and confirm the rendered
   mesh changes after each, not just the CPU image asset. Change opacity, erase,
   undo, and verify stale live pixels disappear. Disable live projection; new
   strokes should remain unapplied until Apply is pressed. Repeated Apply must
   not increase opacity on an unchanged source.
3. Pan/zoom the canvas, leave and return to canvas view, and switch canvases.
   Verify source placement, brush state and active-canvas undo. Inspect existing
   material texture/color handling and alpha edges against a contrasting base.
4. Select the sphere and enter sculpt mode with Ctrl+Tab. Compare all eight
   tools, small/large radius, strength endpoints, soft/hard falloff and each curve.
   Exercise F and Shift+F adjustments. Check deformation at seams and poles.
5. Make a stroke that changes topology; immediately exit sculpt. Confirm the
   final deformation remains, re-enter, and inspect UV corners and connectivity.
   Verify the same customized brush state remains selected. Try repeated exits,
   mode switches while a stroke is active, and pointer/focus interruption.
   While sculpting, plain Tab and Add Canvas must not activate another brush.
   Rejected mode entries must show a dismissible error even outside paint/sculpt.
6. For sculpt history, establish a visible deformation, then undo and redo it.
   Capture at least three unchanged frames at each endpoint to calibrate pixel
   noise. Check restoration over the pixels that actually deformed, and require
   an actual transition from the prior endpoint. A small whole-viewport average
   difference alone cannot establish restoration. While a new stroke is still
   active, first establish visible deformation, then press Escape and verify its
   complete rollback with the same regional/noise checks. Undo and make a new
   accepted stroke; redo must become unavailable. Verify history buttons remain
   disabled during active transactions. At release and Exit, a final rejected
   stroke must roll back and emit `sculpt_stroke_rejected` to the user.
7. Drag every slider off the panel into the viewport and release both inside and
   outside it. No paint/sculpt stroke should start from the widget drag. Focus
   numeric/color controls and press shortcuts; viewport tools should stay idle.
   Confirm F/Shift+F adjustments with a click held into a drag; that press must
   never become a sculpt stroke. Resize and test a scaled display. Check for
   clipped controls and stale capture.

A native failure is a release blocker even if the mocked browser harness or CPU
suites pass. Report exact failing step, input sequence, expected/actual behavior,
and the inspected image or log. Do not merge temporary visualization branches.

## Native pointer and keyboard ordering

Native forwarding reads Bevy's ordered `WindowEvent` stream. The editor sends
a pending pointer move before each button, wheel, keyboard or focus event.
Consecutive hover updates can share a frame. Brush tools receive all samples
that belong to the scene, including their pressure and the first dab.

A press inside a control belongs to that control until release. A scene
stroke that reaches a panel ends at its last valid sample. A selection or
focus click requires a real press and release on the same object. A later
hover in the same frame cannot redirect it. The editor tests clicks against
the same surface as hover, including a sculpt or painted displacement.

Losing focus releases held buttons and clears local modifiers. Another
focus gain in the same batch allows a fresh shortcut, including Save after
canceling Close. Each editor handles the period shortcut where it can tell
whether the user is typing a decimal. A mesh tool accepting numeric input
also keeps the camera still.

Each native editor reports its own layout. The Svelte bridge sends the first
rectangles immediately and coalesces later changes on an animation frame or
a 16 ms timer. CEF waits for a layout before admitting scene presses.

Bevy tests cover layout, focus, wheel origins, scaling and event ordering.
The egui suite includes a complete click followed by motion between frames
and a second click queued at a different control. Dioxus exercises the
mounted button, renderer replies and the next file shortcut. The CEF
workflow checks actual window pixels against unchanged-frame noise.
Cancellation needs a visibly deformed active stroke. Undo and redo must
restore the measured region. Keep hosted results separate from local runs.
