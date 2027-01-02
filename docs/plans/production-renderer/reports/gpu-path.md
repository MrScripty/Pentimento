# Complete GPU path, January 2027

Dated record of milestone M3. The [plan](../plan.md) holds the current state.

## What it does

The card makes camera rays, walks the scene, reads textures, samples light and surfaces, sums the picture with its passes and cleans it. The processor prepares the scene and receives the picture. Traversal is a compute shader: hardware ray queries need unsafe code, which the renderer forbids.

It takes everything that an editor can build: painted and packed textures, cutouts, clear coat, sheen, skin, leaves, nested glass, projected patterns, lamps with size, panoramas, glowing meshes, canvases and depth of field. The traced view, saved pictures, animations, the queue and the Light Mixer use it. MaterialX graphs, fog, the Halton sampler and adaptive sampling were refused at this point. They [followed with the materials](materials.md#graphs-fog-and-samplers-on-the-card), and the older hybrid and resident paths went.

## Agreement with the processor

The [tests](../../../../crates/renderer/src/shot/native/gpu_progressive/tests.rs) compare blocks of pictures traced with different seeds on both devices, and judge the differences by the noise. They passed on both cards on 1 January 2027.

| Scene | Difference of the mean, NVIDIA and Intel |
| --- | --- |
| Coats, metal and velvet | below 0.2% |
| Smooth, rough and nested glass | below 0.15% |
| Skin and leaves | below 0.15% |
| Textures, cutouts and glowing meshes | below 0.1%, and 1.5% in a nearly dark picture at the last bounce |
| Each lamp, lobe and bounce kind of the Light Mixer | below 0.1% |

The noise filter on the card equals the one on the processor within 0.2%.

## Time and memory on the reef

1600 × 1000 pixels, 3 bounces. Other programs used the same cards and the processor, so these are lower bounds.

| | GeForce RTX 5090 Laptop | Intel Arrow Lake graphics |
| --- | --- | --- |
| Copy of the scene | 7–10 s | 2–3 s |
| Paths a second | 2.9–4.4 million | 0.2 million |
| Noise filter | 0.02–0.03 s | 0.07 s at 800 × 500 |

The scene takes 2 to 3 GB on the card. In the editor window 24 samples were done 26 seconds after the picture began. The Light Mixer shows its first mix of four lamps after about 18 seconds, where the processor needs 79.

The Intel graphics is about as fast as the processor, so the editor chooses only a separate card by itself.

## Found on the way

* The Mesa 25.2 driver for Intel lost most hits when the tree walk had a loop of its own to skip entries of its stack. The walk is written without it. Run the tests with `WGPU_ADAPTER_NAME=Intel` after changes to the walk.
* A dropped scene keeps its memory on the card until the device is asked. A new copy asks first. Restarting the reef works with 2.5 GB of free memory.

## Not checked

AMD cards, Windows and macOS. Cards without other load. The comparison with Cycles is milestone M7.
