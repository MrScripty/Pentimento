# Pentimento

**Sculpt, texture, light and render 3D art.** Pentimento is a desktop app, free and open source under the permissive [Apache 2.0 license](LICENSE).

![The Paint workspace with a lit reef scene: an octopus on a mossy rock, with corals, kelp and a crab around it, and brushes, colors and layers in the dock](docs/images/painting.jpg)

*The reef in the Paint workspace: 30 objects and 6.4 million triangles, textured with procedural materials on layers.*

The usual route goes through several programs: one to sculpt, one to texture, one to render, with an export at every step. Pentimento keeps it in one scene, where you switch between four modes and nothing has to be exported or baked in between. Sculpt an object that is already painted and its paint and materials come along.

A *pentimento* is an earlier idea that shows through a finished painting. Here too, earlier decisions stay within reach: paint sits on layers, materials stay editable, and height stays separate from the shape until you bake it in.

## Four modes, one scene

| Mode | What you do there |
| --- | --- |
| **Object** | Arrange the scene, place lights, set up the camera and render |
| **Paint** | Paint on the model or on a flat canvas, and build materials |
| **Sculpt** | Shape the surface with brushes, like clay |
| **Edit mesh** | Model with vertices, edges and faces |

### Paint

The brush lies on the surface and follows its curves, so strokes don't stretch on sides that face away from you and don't break at texture seams.

- Brush, eraser, smudge, blur, sharpen, clone, dodge, burn, fill and gradient, with nine brush tips, pen pressure, a stabilizer and mirroring
- Color, roughness, metal and height, painted together or one at a time
- Layers with masks and 18 blend modes, and adjustments such as levels, hue and blur
- Projection: draw on a flat canvas in front of the model and project it onto the surface
- No unwrapping needed first: objects without usable texture coordinates get them when you start to paint

[How painting works](docs/surface_painting.md)

### Materials

Fill a layer with one of fifteen built-in materials, such as marble, mossy rock or skin, then open it as a node graph and change it. 44 kinds of node cover patterns, colors, math, shading and the shape itself: worn edges, dirty creases, hidden corners and thin parts are found on the object rather than painted by hand. Materials follow the shape when you sculpt, and you can turn them into ordinary paint whenever you like.

Shading is part of the graph too. Light spreads below the surface of skin and wax and glows through thin parts, and leaves let it through from behind. Mix two of these surfaces with a mask, or with anything else a node gives.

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

### Light and render

- Point, spot, sun and area lights with shadows, soft ones from area lights
- Light patterns: the moving net of light below waves, or your own picture as a slide in front of the lamp
- Water and haze that take light away with distance, with light shafts and drifting particles
- A sky, built-in studio setups, or your own HDR panorama
- Exposure, five kinds of tone mapping, depth of field, bloom and ambient occlusion
- Pictures of up to 8192 pixels a side, with a transparent background if you want one

### Files

| | Formats |
| --- | --- |
| Import | glTF, GLB, OBJ, STL, PLY |
| Export models | GLB, OBJ |
| Export textures | PNG |
| Export pictures | PNG, or EXR with 16 bits a channel for grading |
| Projects | One `.pentimento` file, in a [documented format](docs/project-format-v5.md). Materials are stored as their nodes, so files stay small |

## Try it

There are no ready-made downloads yet, so you build it yourself. You need Linux on x86-64, a graphics card with Vulkan, Rust stable, Node.js 22.12 or newer, and a few [system packages](docs/getting-started.md#prerequisites).

```sh
git clone https://github.com/MrScripty/Pentimento.git
cd Pentimento
./launcher.sh --install
./launcher.sh --build-release --frontend cef
./launcher.sh --run-release --frontend cef
```

The first build takes a while, because it compiles the engine and fetches the matching browser runtime. [Setup, other builds and troubleshooting](docs/getting-started.md).

## Where it stands

Pentimento is in active development. Expect rough edges, and keep backups of work you care about.

- Linux on x86-64 is the only supported platform. Windows and macOS don't run yet.
- There is no animation. Imports leave out skeletons, animation, shape keys and vertex colors.
- Pictures come from the same real-time renderer as the viewport. There is no path tracer.

## Work on the code

The engine is written in Rust on [Bevy](https://bevyengine.org). Four interfaces share it:

| `--frontend` | What it is |
| --- | --- |
| `cef` | The main desktop app, with a Svelte interface |
| `electron` | The same interface, with the engine compiled to WebAssembly |
| `egui` | An all-Rust interface with the full set of tools. Experimental |
| `dioxus` | A lighter Rust interface, without the node editor, lights and import |

| Where | What |
| --- | --- |
| [`crates/scene`](crates/scene) | The scene: modes, tools, lights, files |
| [`crates/painting`](crates/painting), [`crates/sculpting`](crates/sculpting) | The paint, material and sculpt engines |
| [`crates/ipc`](crates/ipc) | The messages between the engine and the interfaces |
| [`ui`](ui) | The Svelte interface |

Run the checks with `./launcher.sh --test`. Good places to start reading are the [architecture](docs/adr/ADR-001-active-frontends-and-contract-ownership.md), [workspaces and shortcuts](docs/brush_panels.md) and [how materials are computed](docs/performance/live-materials.md). Keep the committed Cargo and npm lockfiles; the launcher installs from them. Interfaces that are no longer developed are in [`legacy`](legacy/README.md).

## License

[Apache 2.0](LICENSE). Vendored libraries and fonts, and [code from other projects](THIRD_PARTY_NOTICES.md), keep their [own licenses and notices](vendor/README.md).
