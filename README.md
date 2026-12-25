# Pentimento

**Sculpt it, paint it and light it in one place.** Pentimento is a free 3D art studio for Linux, open source under the permissive [Apache 2.0 license](LICENSE): use it, change it and build on it, also in commercial work.

![An octopus on a mossy rock in a reef, painting blue rings on its own skin, with a crab in front of it](docs/images/octopus.jpg)

*Concept art of our reef scene. Its colors and textures are Pentimento material graphs; the light was drawn in a separate preview renderer and graded afterwards. The same scene in the editor is below.*

A *pentimento* is an earlier idea that shows through the finished painting. That is how this editor works: clay, height, materials and paint stay in layers, so you can go back to an earlier decision without starting over.

## What you can do

### Paint directly on the model

![The Paint workspace with the lit reef scene, and brushes, colors and layers around it](docs/images/painting.jpg)

*The reef in the Paint workspace: 30 objects, 6.4 million triangles, procedural materials on layers.*

The brush lies on the surface and follows its curves, so strokes are not stretched on sides that face away from you. Paint color, roughness, metal and height, on layers with masks and 18 blend modes. Smudge, blur, clone, dodge and burn work across texture seams. You can also draw on a flat canvas and project it onto the model.

[How surface painting works](docs/surface_painting.md)

### Sculpt with millions of faces

Clay, crease, grab, snake hook, pinch and more, with masks, symmetry, surface reliefs and pressure. Work on several detail levels, add detail only where the brush goes, or rebuild the surface in even quads that follow guides you draw. The tools are built and measured for objects of five million faces; there is no fixed limit beyond your memory.

[Sculpting tools](docs/sculpt-tools.md)

### Build materials that know the shape

Start from marble, mossy rock, old copper or one of the other built-in materials, then change it in a node graph. Masks find worn edges, creases, hidden corners and sides that face up. Materials stay live: they follow when you sculpt, and can be turned into ordinary paint at any time. Painted height can shade the surface, move it, or become real geometry.

### Model, light and render

- **Model** with extrude, inset, bevel, loop cut and knife.
- **Light** with point, spot, sun and area lights, built-in studios, a sky, or your own HDR panorama.
- **Render** pictures at any size, with depth of field, bloom or a transparent background.
- **Import** glTF, OBJ, STL and PLY. **Export** glTF and OBJ, and textures as PNG.

## Try it

You need Linux on x86-64 with a Vulkan-capable graphics card, Rust stable, Node.js 22.12 or newer, and a few [system packages](docs/getting-started.md#prerequisites).

```sh
git clone https://github.com/MrScripty/Pentimento.git
cd Pentimento
./launcher.sh --install
./launcher.sh --build-release --frontend cef
./launcher.sh --run-release --frontend cef
```

The first build takes a while: it compiles the engine and fetches the matching browser runtime. [Setup, other builds and troubleshooting](docs/getting-started.md).

## Where it stands

Pentimento is in active development. Expect rough edges, and keep backups of work you care about.

- Linux x86-64 is the only supported platform. Windows and macOS do not run yet.
- Imports leave out vertex colors, skeletons, animation and shape keys.
- Projects are saved as local `.pentimento` files, in a [documented format](docs/project-format-v4.md).

The interface comes in four versions that share one engine:

| `--frontend` | What it is |
| --- | --- |
| `cef` | The main desktop app, with a Svelte interface |
| `electron` | The same interface with the engine compiled to WebAssembly |
| `egui` | An all-Rust interface with the full set of tools. Experimental |
| `dioxus` | A lighter Rust interface, without the node editor, lights and import |

## Work on the code

```sh
./launcher.sh --test
```

| Where | What |
| --- | --- |
| [`crates/scene`](crates/scene) | The scene, on the [Bevy](https://bevyengine.org) engine: modes, tools, lights, files |
| [`crates/painting`](crates/painting), [`crates/sculpting`](crates/sculpting) | The paint, material and sculpt engines |
| [`crates/ipc`](crates/ipc) | The messages between engine and interfaces |
| [`ui`](ui) | The Svelte interface |

Good places to start reading: [architecture](docs/adr/ADR-001-active-frontends-and-contract-ownership.md), [workspaces and shortcuts](docs/brush_panels.md), [sculpting performance](docs/sculpt-performance.md) and [live materials](docs/performance/live-materials.md). Keep the committed Cargo and npm lockfiles; the launcher installs from them. Discontinued interfaces live on in [`legacy`](legacy/README.md).

## License

[Apache 2.0](LICENSE). Vendored libraries and fonts, and [code from other projects](THIRD_PARTY_NOTICES.md), retain their [own licenses and notices](vendor/README.md).
