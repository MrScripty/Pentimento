# Pentimento

**Model, sculpt, paint, animate and render 3D art.** Pentimento combines a reusable Rust engine, a [headless agent API](docs/agent-api.md), four editor implementations and a browser build under the [Apache 2.0 license](LICENSE).

![The Paint workspace with a lit reef scene: an octopus on a mossy rock, with corals, kelp and a crab around it, and brushes, colors and layers in the dock](docs/images/painting.jpg)

*The reef in the Paint workspace: 30 objects and 6.4 million triangles, textured with procedural materials on layers.*

The usual route goes through several programs: one to sculpt, one to texture, one to render, with an export at every step. Pentimento keeps it in one scene, where you switch between four modes and nothing has to be exported or baked in between. Sculpt an object that is already painted and its paint and materials come along.

Pentimento takes its name from the different implementations of the editor. All four share the same scene and editing tools. Paint sits on layers, materials stay editable, and height stays separate from the shape until you bake it in.

## Download

Pentimento 0.1.0 is an early version with the egui editor and the command-line agent.

| System | Installer |
| --- | --- |
| Linux, 64-bit (Ubuntu 24.04 or newer, or a similar Debian-based system) | [`.deb`, 54 MB](https://github.com/MrScripty/Pentimento/releases/download/v0.1.0/pentimento-0.1.0-linux-x86_64.deb) |
| Windows, 64-bit | [`.exe`, 46 MB](https://github.com/MrScripty/Pentimento/releases/download/v0.1.0/pentimento-0.1.0-windows-x86_64.exe) |
| Mac with Apple silicon | [`.pkg`, 69 MB](https://github.com/MrScripty/Pentimento/releases/download/v0.1.0/pentimento-0.1.0-macos-arm64.pkg) |

Windows and macOS warn that the installer comes from an unknown developer, because it isn't signed yet.

To explore the scene in the picture above, download the [reef project (92 MB)](https://github.com/MrScripty/Pentimento/releases/download/v0.1.0/reef-demo-small.pentimento) and open it with **File → Open**. It needs about 9 GB of free memory.

The [release notes](https://github.com/MrScripty/Pentimento/releases/tag/v0.1.0) have the details and checksums.

## Four modes, one scene

| Mode | What you do there |
| --- | --- |
| **Object** | Arrange the scene, place lights, set up the camera and render |
| **Paint** | Paint on the model or on a flat canvas, and build materials |
| **Sculpt** | Shape the surface with brushes, like clay |
| **Edit mesh** | Model with vertices, edges and faces |

In egui, open **Objects** with **Ctrl+F** or **⌘F** in Object mode.
[Find a part by name or ID](docs/getting-started.md#arrange-a-scene-in-egui),
hide it, frame it or enter an exact position, rotation and scale.

### Paint

The brush lies on the surface and follows its curves, so strokes don't stretch on sides that face away from you and don't break at texture seams.

- Brush, eraser, smudge, blur, sharpen, clone, dodge, burn, fill and gradient, with nine brush tips, pen pressure, a stabilizer and mirroring
- Color, roughness, metal and height, painted together or one at a time
- Layers with masks and 18 blend modes, and adjustments such as levels, hue and blur
- Projection: draw on a flat canvas in front of the model and project it onto the surface
- No unwrapping needed first: objects without usable texture coordinates get them when you start to paint

[How painting works](docs/surface_painting.md)

### Materials

Fill a layer with one of fifteen built-in materials, such as marble, mossy rock or skin, then open it as a node graph and change it. Nodes cover patterns, colors, math, shading and the shape itself: worn edges, dirty creases, hidden corners and thin parts are found on the object rather than painted by hand. Materials follow the shape when you sculpt, and you can turn them into ordinary paint whenever you like.

Shading is part of the graph too. Light spreads below the surface of skin and wax and glows through thin parts, and leaves let it through from behind. Mix two of these surfaces with a mask or a pattern. [Glass, clear coat, glow and velvet](docs/plans/surface-nodes/plan.md) can share the same painted surface.

![Six spheres with a painted strip through glass, clear coat, glow, velvet, leaf and skin](docs/images/surface-finishes.png)

*One mask reveals the pale base across each sphere. The WebGL renderer produced this image from a saved project.*

![An octopus with orange skin and blue rings holds a paintbrush, with a crab and corals around it](docs/images/octopus.jpg)

*The same reef rendered in Pentimento, with water, light patterns, skin and leaf shading and depth of field, and color graded afterwards from the .exr file.*

### Sculpt

Twenty brushes, among them clay, crease, grab, snake hook, pinch, scrape and twist, plus a mask brush that protects what you want to keep.

- **Detail where you need it:** let the brush add triangles as you go, or work on several levels and return to the large forms later
- **Rebuild the surface:** remesh, reduce, mirror, or remesh to quads that follow guide lines you draw on the model
- **Painted height becomes shape:** show it as shading, move the surface with it, or bake it into the geometry
- **Large models:** built and measured for objects of five million faces, with no fixed limit beyond your computer's memory

[Sculpting tools](docs/sculpt-tools.md) and [sculpting performance](docs/sculpt-performance.md)

### Model

Move, extrude, inset, bevel, loop cut, knife, bridge and fill, with soft selection. Operations stay adjustable after you apply them, until you start the next one.

### Animate

In egui, select a triangle mesh and press **Ctrl+K** or **⌘K** to
[build a rig or animate shape keys](docs/getting-started.md#animate-a-part-in-egui).
Preview and transfer skin weights between joints, scrub the ruler, edit
cubic tangents and make alternate takes with different timing. Render several
actors together, save editable clips in the project or export them to GLB.

### Light and render

- Point, spot, sun and area lights with shadows, soft ones from area lights
- Light patterns: the moving net of light below waves, or your own picture as a slide in front of the lamp
- Water and haze that take light away with distance, with light shafts and drifting particles
- **Camera → Bounced light** for a diffuse lighting grid that follows edits, with adjustable resolution, ray count and reflected strength
- A sky, built-in studio setups, or your own HDR panorama
- Exposure, five kinds of tone mapping, depth of field, bloom and ambient occlusion
- Choose **Present → Viewport** for the current look or **Path tracer** for CPU rendering. Save a PNG or linear EXR with optional transparency. The picture dialog accepts up to 8192 pixels per side.
- [Manage color](docs/color-management.md) across texture imports, painting, HDR lighting and project rendering. Preserve wide-gamut color in ACEScg and export scene-linear EXR.
- Embed the [headless Rust renderer](crates/renderer/README.md) or use its [JSON Lines agent](docs/render-agent.md) to reuse prepared scenes, inspect lighting statistics and return in-memory images. Choose linear Rec.709 or ACEScg for tracing and export ACEScg or ACES2065-1 EXRs.
- Use the [native path tracer](docs/renderer.md) for CPU or hybrid GPU rendering from a saved project. Apply supported MaterialX graphs per object, sample animation clips, denoise and export lighting passes. Try the [ceramic studio example](docs/images/ceramic.png).

### Files

| | Formats |
| --- | --- |
| Import | glTF, GLB, OBJ, STL, PLY |
| Export models | GLB, OBJ |
| Export textures | PNG |
| Export pictures | PNG, 16-bit linear EXR, or [32-bit EXR with compositing passes](docs/renderer.md#compositing) from the native command |
| Projects | One `.pentimento` file, in a [documented format](docs/project-format-v5.md). Materials are stored as their nodes, so files stay small |

## Build it from source

Build the egui desktop editor on Linux x86-64 with Rust stable, Vulkan and the [system packages](docs/getting-started.md#prerequisites). The [agent CLI](docs/agent-api.md) runs without a display or GPU.

```sh
git clone https://github.com/MrScripty/Pentimento.git
cd Pentimento
./launcher.sh --build-release --frontend egui
./launcher.sh --run-release --frontend egui
```

The first build compiles the engine and its dependencies. To launch the installed editor with an existing project, run `pentimento --open "My sketch.pentimento"`. [Setup, other builds and troubleshooting](docs/getting-started.md).

## Where it stands

Pentimento is in active development. Expect rough edges, and keep backups of work you care about.

The [project goal](docs/goal.md) explains where we're heading, why we maintain four interfaces and how agents and other applications should be able to use the engine headlessly.

- Linux x86-64 is the tested desktop platform. The [installers](#download) for Windows x86-64 and Apple silicon pass automatic checks, but nobody has used them by hand yet. [How releases are built](docs/releases.md).
- The [headless agent](docs/agent-api.md) can edit and save projects, render deterministic CPU previews with indirect lighting and export models. Use `render_viewport` for an offscreen picture with the desktop renderer. The other commands work without a graphics device. Camera, lighting and sampling settings travel with a project.
- Vertex colors survive supported OBJ, PLY and glTF imports and GLB export. The [timeline](docs/agent-api.md#rigging-and-animation) edits skeletal clips and shape keys. GLB carries them between applications. egui and the agent can [render numbered PNG or EXR frames](docs/agent-api.md#render-an-animation).
- The [browser build](docs/releases.md#web-distribution) runs the WASM engine with WebGL 2. Every editor can save a viewport picture or trace paths on the CPU. WebGL previews include depth view, lens blur, ambient occlusion, water, projected lights and a diffuse light grid.

## Work on the code

The engine is written in Rust on [Bevy](https://bevyengine.org). Four interfaces share it:

| `--frontend` | What it is |
| --- | --- |
| `cef` | Native desktop with a Svelte interface |
| `electron` | The same interface, with the engine compiled to WebAssembly |
| `egui` | Priority Rust frontend and reusable UI crate |
| `dioxus` | Native Rust interface with Dioxus components for materials, lights, import and editing |

| Where | What |
| --- | --- |
| [`crates/scene`](crates/scene) | The scene: modes, tools, lights, files |
| [`crates/painting`](crates/painting), [`crates/sculpting`](crates/sculpting) | The paint, material and sculpt engines |
| [`crates/ipc`](crates/ipc) | The messages between the engine and the interfaces |
| [`ui`](ui) | The Svelte interface |

To embed the interface in another Rust host, see the [standalone egui example](crates/egui-ui/examples/embedded.rs). Run it with `cargo run --locked -p pentimento-egui-ui --example embedded`.

Run the checks with `./launcher.sh --test`. Good places to start reading are the [architecture](docs/adr/ADR-001-active-frontends-and-contract-ownership.md), [workspaces and shortcuts](docs/brush_panels.md) and [how materials are computed](docs/performance/live-materials.md). Keep the committed Cargo and npm lockfiles; the launcher installs from them. Interfaces that are no longer developed are in [`legacy`](legacy/README.md).

## License

[Apache 2.0](LICENSE). Vendored libraries and fonts, and [code from other projects](THIRD_PARTY_NOTICES.md), keep their [own licenses and notices](vendor/README.md).
