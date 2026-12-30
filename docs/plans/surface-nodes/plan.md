# Surfaces as nodes

Glass, Clear coat, Glow and Velvet are in the shared catalog. A surface
can be skin, a leaf, glass or plain, mixed by a mask, layered and painted.
The same graph supplies CPU rendering, editable layers and the viewport.
The [agent example](../../agent-api.md#editable-glass) builds an editable
glass material. The checks below cover the Linux renderer and Chromium.

## How it works for the artist

A new kind of link, **Surface**, joins surface nodes to the **Material** node. Every input of
a surface node takes a value or a pattern, as in the rest of the graph.

| Stage | Node | For |
| --- | --- | --- |
| 1 | Standard | Color, roughness, metal, reflections: what a material is today |
| 1 | Skin and wax | Light that spreads below the surface: amount, reach in centimetres, color of the spread light, and thin parts that glow |
| 1 | Thin leaf | Light that passes through: amount, color of the far side |
| 1 | Mix surfaces | One surface to another by a value or mask |
| 2 | Glass, Clear coat, Glow, Velvet | As their names say |

An object can be given such a graph in Object mode too, without entering Paint. A graph
without patterns needs no texture.

## Decisions

- Surface nodes work out properties for each texel, like all other nodes, and one shader of
  the renderer draws them. Graphs are not turned into shader programs: layers, hand-painted
  masks, export and the processor's reference would not work with those, and every edit
  would wait for a compiler. Mixing therefore mixes properties, not finished light. This is
  exact where the inputs are, and close to what an artist expects between two surfaces.
- Light below the surface is real spreading: the diffuse light of such pixels is kept apart,
  blurred by distance on the surface with a diffusion profile, and joined again with
  color. Energy is kept. Translucency alone does not count.
- An older project and a graph without surface nodes look and cost the same as before. New
  textures exist only for properties that are used.
- The processor's evaluator stays the reference, and the graphics card's agrees with it.
- All interfaces keep building; Svelte and egui show the new nodes from the catalog.
- In Object mode only a graph that is the same everywhere is accepted. Another is refused
  with a sentence that points to Paint. Making a layer there silently would give an object a
  texture, a UV layout and a history that nobody asked for.

## What the renderers do

Glass in the viewport uses the opposing face for thickness and samples
the picture behind the object in the refracted direction. An open pane
keeps its sheet thickness. Objects outside the picture and deeper layers
can be missing. Use the path tracer for light paths through multiple
closed surfaces. Give a ray at least two bounces to enter and exit.

Coat narrows and strengthens the highlight in the viewport. The path tracer
puts a reflecting layer on top. Velvet adds light along the
rim of a surface. Glow emits up to four times the base colour. These are
approximations. A mixed surface can combine all four properties. A uniform
graph uses material fields. A painted graph adds one four-channel tile
for the new finishes when needed. GLB carries the values or masks in its
transmission, clearcoat, emissive strength and sheen extensions. Keep a
Pentimento project to edit the nodes again.

## Image and round trip checks

The [surface study](../../../tests/agent/finishes.py) builds and saves six
spheres, opens each scene in a new process and takes real PNG pictures.
A painted mask cuts a pale stripe through every finish. The test checks
the mask at the UVs hit by the camera, the rendered stripe, the colour
of an unmasked patch and the difference from a plain material. A second
scene places a glowing strip behind a glass sphere next to wax. It checks
both refraction and reflections against a transparent background.

With the agent, web distribution, Pillow and Chromium installed, run from
the workspace root using empty output directories.

```sh
python3 -B tests/agent/finishes.py target/release/pentimento-agent target/native-study
CHROMIUM_PATH="$(command -v chromium)" HEADED=1 xvfb-run -a python3 -B tests/agent/finishes.py target/release/pentimento-agent target/web-study --render browser --compare target/native-study
python3 -B tests/agent/layers.py target/release/pentimento-agent
cargo test --locked -p pentimento-scene --all-features --lib look::scattering:: -- --include-ignored --test-threads=1 --nocapture
cargo test --locked -p pentimento-scene --all-features --lib look::area_shadows::tests::scattering:: -- --include-ignored --test-threads=1 --nocapture
```

On 27 December 2026 both Vulkan on the RTX 5090 Laptop and Chromium
SwiftShader enlarged a 20-pixel stripe to 48 pixels. Across five images
the largest mean absolute difference for one channel was 0.57 on a scale
of 0 to 255. Up to 46 pixels per channel differed by more than 16. The
test allows some variation in antialiasing along the outline. Separate
[layer tests](../../../tests/agent/layers.py) check the channels after
GLB export, fresh import, save, reopen and another export.

## Physical reference checks

| Check | Result |
| --- | --- |
| Spreading beside the theory (Burley) | Within 0.3 % of the brightest light over blocks of 8 pixels; the grain of single pixels is 1.4 % |
| Total light | 0.998 to 1.0005 of what a surface without scattering returns, with shadows, area lamps, surroundings, smoothed edges and darkened corners |
| Gap between two objects | No light crosses |
| Sheet lit from behind, thin and thick parts | Thin parts shine, a thick body stays dark |
| EXR pictures, in air and in water | Agree with the viewport within 0.3 %; values above 1 are kept |
| Card beside processor | All built-in materials, with their shading |

## Cost of spreading light

The table gives the sum of timed GPU passes in milliseconds at 1920 × 1080.
It excludes CPU work and presentation. The earlier measurements used
the same model of graphics card. They were taken under different loads,
so the columns show the range of observed costs. The current run used
the `time_of_scattering` test above on 27 December 2026.

| Surface | Earlier sphere | Sphere | Earlier 5M faces | 5M faces |
| --- | ---: | ---: | ---: | ---: |
| Ordinary | 0.37 | 0.62 | 1.7 | 2.91 |
| Spread 1 cm | 0.80 | 1.37 | 3.3 | 4.04 |
| Spread 20 cm | 2.8 | 4.70 | 10.2 | 9.83 |
| Spread 20 cm with thin parts glowing | 3.9 | 5.74 | 11.1 | 12.46 |

For the last row, the main opaque pass took 10.15 ms and the two
additional light passes together took 0.98 ms. The largest cost is
gathering neighbouring samples when shading the visible surface.

## Cost of live layers

The [latency benchmark](../../performance/live-materials.md) used a 4096 ×
4096 texture, 316 sectors, the ACES camera and the same graphics device.
The first three columns are median milliseconds to a visible update.
The last two describe sustained dragging. Peak process memory over all
three materials was 5,919,492 KiB. The run used the development profile.

| Material | All settings | Early setting | Late setting | Longest frame while dragging | Updates per second |
| --- | ---: | ---: | ---: | ---: | ---: |
| Wood | 269 | 281 | 29 | 49 ms | 3.5 |
| Leaf | 434 | 196 | 27 | 58 ms | 5.1 |
| Skin | 592 | 182 | 23 | 28 ms | 5.2 |

```sh
LIVE_TEXELS=4096 LIVE_SECTORS=316 LIVE_REPEATS=3 LIVE_MATERIALS=skin,leaf,wood cargo test --locked -p pentimento-scene --all-features --lib live_latency::benchmark_changed_materials -- --ignored --test-threads=1 --nocapture
```
