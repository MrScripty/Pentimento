# Building on Pentimento in Rust

The source kit includes the headless Rust libraries, the egui workspace,
the [agent protocol](agent-api.md), two examples in an independent Cargo
workspace and the matching dependency locks. Use the same version of the
crates together. The examples run without a display server or graphics device.

## Try both hosts

From the root of the extracted SDK or the full source tree, run these commands
with a recent stable Rust toolchain. Give the first command a new output directory.

```sh
cargo run --locked --manifest-path examples/rust-agent/Cargo.toml --target-dir target -- target/demo
cargo run --locked --manifest-path examples/rust-agent/Cargo.toml --target-dir target --features editor --example embedded
```

The [first program](../examples/rust-agent/src/main.rs) plans a scene, sculpts,
paints, adjusts the material, adds a light, renders, undoes and redoes. It
opens the saved project in a separate process, compares the two pictures,
renames the object, saves again and exports a GLB. The [second host](../examples/rust-agent/src/embedded.rs)
uses the actual egui controls to create an object and undo it in the host's own session.

## Use the crates in your application

Keep the extracted directory intact. For an application beside it, start with
the following entries in your workspace manifest.

```toml
[dependencies]
pentimento-scene = { path = "../pentimento-sdk/crates/scene", features = ["agent"] }
# Optional, only for hosts that need the workspace
pentimento-egui-ui = { path = "../pentimento-sdk/crates/egui-ui" }

[patch.crates-io]
pulp = { path = "../pentimento-sdk/vendor/pulp-0.22.3" }
```

The patch belongs at your Cargo workspace root. Keep a lockfile for your
application. See [the dependency notices](../THIRD_PARTY_NOTICES.md) and
[the separate host manifest](../examples/rust-agent/Cargo.toml).

| Library | Use it for |
| --- | --- |
| `pentimento_scene::agent` | Typed project sessions, grouped edits, queries, CPU and viewport rendering, and file operations |
| `painting` | Brushes, layers, surfaces and material graphs |
| `sculpting` | Editable surfaces, strokes, masks, topology and geometry processing |
| `pentimento_egui_ui` | Embedding the editor's controls, including its matching egui and IPC types |
| `pentimento_frontend_core`, `pentimento_ipc` | Shared UI state, commands and reports for native adapters |
| `pentimento_config` | Host configuration |

Use `Command::RenderViewport` to draw the session camera without a window.
Only that command needs a graphics device. The [rendering guide](agent-api.md#offscreen-viewport)
covers device errors and cancellation.

If your application already has a Pentimento Bevy scene, use
`pentimento_scene::PictureRender::start` with a `PictureRequest` to return
PNG or EXR bytes in memory. The filename extension selects the format. The
selected renderer comes from the scene and the requested size and alpha
become undoable settings. Call `advance` with a path budget between frames
and consume its first result. Keep updating the Bevy app when
`waiting_for_frame()` returns true. Drop the job to cancel. A viewport
frame sees the live scene, so keep the camera and artwork still during
capture. The CPU renderer takes a snapshot at the start.

For the egui host, keep one snapshot, runtime and context per editor.
`show_root_ui` occupies the viewport and installs the editor's theme.
`show_workspace` uses the space left after your own panels and respects
your context preferences. Route its commands to your host after each frame
and update the snapshot with `apply_bevy_message`. Use `WorkspaceOutput::scene`
for drawing and exclude `ui_regions()` and modal dialogs from scene input.
The example implements the add-object message. A full application also needs
handlers for the other commands and a scene renderer.

## Build the agent and documentation

```sh
cargo build --locked -p pentimento-scene --features agent --bin pentimento-agent
python3 -B tests/agent/acceptance.py target/debug/pentimento-agent
cargo doc --workspace --locked --no-deps --features pentimento-scene/agent
```

Use the `.exe` suffix on Windows. Read `target/doc/pentimento_scene/agent/index.html`
for the typed API. A Rust session owns its document, history and revision
counter. The process interface uses the same implementation.
