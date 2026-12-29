# Pentimento’s goal

Build a 3D creation engine that agents can operate end to end, artists can trust
with their work, and other applications can embed. Put every creative operation
in reusable, headless Rust crates. Give artists the same editor in egui, CEF
with Svelte, Dioxus and Electron with Svelte and WebAssembly. Deliver it on
Linux, Windows and Apple silicon Macs, and make it deployable in a browser.

The different implementations are part of why Pentimento has its name. Keep
all four. Give **egui first priority** because other applications should be
able to reuse its tools and workspaces as well as the engine beneath them.

This is the direction for development. The [README](../README.md#where-it-stands)
describes what works today.

## Start by protecting complete projects

The [complete projects plan](plans/complete-projects/plan.md) tracks the
current work, test results and remaining risks.

**Every project Pentimento can create must be possible to save, reopen and
continue editing.** There is no fixed object count. Available memory, storage,
device capabilities and the demands of the operation determine what fits.

The first regression to close is a scene with 257 objects. Add the last object
through the ordinary primitive tool, edit it, save, close the process, reopen
and edit it again. Compare the whole scene before and after. Repeat with
duplication, import and a headless caller, then with progressively larger
scenes that fit the test machine. A higher constant or a refusal at object
257 would leave the problem unsolved.

- Remove the 256-object assumption wherever it affects creation, import,
  editing, history or persistence. Preserve separate objects and their
  identities. Audit related limits on textures, layers, geometry, counters,
  arrays and metadata so the file format can represent what the editor makes.
- Keep one portable, self-contained `.pentimento` project. Preserve editable
  geometry, sculpt levels and masks, UVs, paint layers, material graphs,
  source assets, lights, cameras, render settings and every new authoring
  feature. Verify that further edits still work after loading on another
  machine without the original source files. Document session-only state.
- Keep older projects readable. Version and test migrations when the
  [project format](project-format-v5.md) needs to change. Validate incoming
  data and allocation sizes. On resource exhaustion, report what ran out,
  preserve the working document and leave the last good save intact.
- Track revisions so a background save marks only the captured revision as
  saved. Protect unsaved edits on New, Open, close and shutdown. Finish or
  safely cancel pending writes. Provide autosave, crash recovery and explicit
  conflict handling for external changes.
- Protect every export destination, including OBJ material files and textures.
  Show callers the full set of conflicts, require agreement for the files being
  replaced and recover consistently from partial failure.

Test interrupted writes, full disks, low memory, damaged files, edits during a
save and closing during a save. Check both the recovered artwork and the files
left on disk.

## Make agents primary users

An agent should be able to discover the available tools, inspect a project,
plan an edit, perform it, examine the result and recover from an error without
a window, simulated input or knowledge of panel layout. Another application
should be able to do the same by depending on the Rust crates alone.

- Give the Rust API typed operations and queries, stable object identities,
  explicit units and coordinate spaces, documented defaults, capability
  discovery and structured errors with useful recovery options.
- Provide a versioned, machine-readable interface to the same operations for
  agents outside Rust. Include runnable examples and compatibility tests.
  Keep the public API independent of GUI state and private engine internals.
- Support grouped edits, undo and redo, cancellation, progress and definitive
  completion results. Let callers detect stale edits, determine what changed
  and know when retrying is safe. Make randomness controllable where it
  affects results.
- Support offscreen previews, rendering and export. Report device requirements
  explicitly and keep unrelated operations usable without a display.

Prove this with an external consumer. Have it build a scene, sculpt and paint
an object, adjust a material and lights, render a preview, undo and redo an
edit, save, reopen in a fresh process and export. Then open the same project
in egui, change it and let the agent continue from that change.

## Deliver the same editor in every frontend

Use egui as the first implementation to exercise reuse in a second host.
Keep each frontend idiomatic to its stack. Match the visual design, layout,
tool availability, defaults, shortcuts, pointer and pen behavior, accessibility,
feedback, undo and results across all four. Keep creative decisions and
document state in the engine. The [frontend architecture decision](adr/ADR-001-active-frontends-and-contract-ownership.md)
records current integration and message ownership.

Run the same representative workflows through each real frontend. Compare
screenshots at matched sizes and scales, resulting project state and rendered
output. Track discrepancies until resolved. While a capability is missing,
report it clearly and prevent controls from silently doing nothing.

Exercise the WASM engine in an ordinary browser independently of Electron.
Provide browser-appropriate project storage, import, download and recovery.
Verify that a browser project can make a round trip through a desktop editor.

## Complete the creative workflows

Make existing tools reliable together before major optimization work. Finish
the [surface nodes](plans/surface-nodes/plan.md), including glass, clear coat,
glow and velvet, and [bounced lighting](plans/patterned-and-bounced-light/plan.md).
Extend modeling, sculpting, painting and materials, add rigging and animation,
and preserve skeletons, animation, shape keys and vertex colors through supported
file formats. Add offline path tracing alongside real-time rendering.

Carry each capability through the headless API, appropriate history and
recovery behavior, editable project storage, all four interfaces and relevant
import, render and export paths. Judge completion by the artwork a caller can
create, save, revise and deliver.

## Ship and maintain releases

- Build, package and publish installable releases for Linux, Windows and macOS
  on Apple silicon only. Distribute the reusable crates and API documentation
  with compatible versions. Produce a deployable WASM web build.
- Restore CEF sandboxing and verify runtime isolation, dependency provenance
  and bundled resources. Test installation, editing, saving, reopening,
  rendering, upgrading and recovery using the packaged builds on each target.
- Keep routine CI fast. Run focused checks for affected code and its consumers,
  share build outputs where compatible, cache dependencies and cancel obsolete
  runs. Avoid duplicate push and pull request jobs. Keep headless checks
  independent of browser runtime installation.
- Run broader platform, frontend and hardware checks for relevant changes,
  scheduled coverage and release candidates. Have release CI verify the exact
  artifacts it publishes, including applicable signatures, checksums and
  notices. Track runtime, cost and missed regressions to tune the checks.
- Keep setup, API examples, project formats, support status and release
  instructions current. Retire duplicated checks and obsolete guidance once
  the useful coverage and decisions have a clear home.

## Keep advancing the engine

Review complexity by asking which responsibilities have become intertwined,
which decisions have multiple owners and what must change together. Keep
coherent modules intact regardless of length. Separate concerns when doing
so lets them evolve independently or makes their behavior easier to verify.

Address performance problems immediately when they prevent correct work.
Once workflows are complete, pursue sustained improvements in scene capacity,
memory per painted texel, stroke latency, material updates, remeshing, file
operations and render quality and speed. Measure real projects on modest and
high-end hardware, including browsers. Compare peak memory, time to a usable
result, worst interactive stalls and output fidelity against a recorded baseline.

After each release, choose the next limitation from real agent and artist
workflows. Demonstrate what became possible, measure the cost and preserve
the result in a repeatable example or regression test.
