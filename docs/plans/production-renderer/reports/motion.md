# Motion and effects, January 2027

Dated record of milestone M5. The [plan](../plan.md) holds the current state.

## Motion blur

Meshes, skeletons, shape keys and the camera blur while the shutter is open, on the processor and on the card. The shutter is part of the view and of saved scenes.

Each path draws one moment. A pixel therefore sees the shadow, the reflection and the object at the same time. Nothing is drawn for scenes at rest: their pictures keep every random number, and the card compiles them without any code for motion.

The editor samples the clip at the beginning, in the middle and at the end. It adds moments until the straight way between two of them is within 1% of the true one, at most nine.

**Limits** Lamps, canvases, water and haze hold still. Animated objects with material displacement are refused. The boxes of a mesh hold its whole way, so fast objects trace more slowly.

## Smoke and clouds

Every closed object can be filled with smoke, whose density changes from cell to cell. Light is scattered in it as often as it takes. Both devices trace it, and bodies may overlap.

The density scales all coefficients alike. The way through smoke therefore counts like another length in even fog, and its laws stay exact. There is no majorant and no chance in shadows, which keeps the light of lamps smooth.

Before, light was scattered once. A thick white cloud then showed an eighth of the light that a white wall does. Now it shows as much as the exact solution for an endless one.

Light picks up the color at every turn. The editor therefore chooses how much is lost so that thick smoke shows the color of the object.

**Limits** One color for all of the smoke of an object. Files from simulations (OpenVDB) can't be read yet. Smoke doesn't move during a picture.

## Light below surfaces

Light that enters skin, wax or leaves is followed from turn to turn until it leaves the object. Before, it came out at distances that hold for flat and endless bodies. A wax ball with a radius of 0.5 m and a mean path of 0.3 m lost a third of its light that way.

Shapes that are open where the light enters, such as a single sheet, keep the old way. Both agree on a flat body.

**Costs** The reef, which is full of such materials, traces at 2.07 in place of 2.56 million paths a second.

## Shared shapes

Objects with the same shape keep it in memory once, in the renderer and on the card. The editor finds them by their contents, so duplicates count too. It shares where that saves 50,000 faces or more. Below that, separate shapes are faster, because their boxes can be sorted together.

| 4,000 trees of 250,020 faces, a billion in all | |
| --- | --- |
| Memory of the card | 382 MB |
| Loading | 0.5 s |
| 1600 × 900 with four bounces | 2.3 million paths a second |

**Limits** A shape that moves or bends during a picture is not shared, nor is smoke in the editor. The editor still copies every object before it finds the same ones, so that step needs memory for all.

## Hair

A strand is a chain of straight pieces that face each ray like a ribbon. Where a ray hits it across its width decides how light bends in it, so nothing is lost by leaving out its round section. The editor grows strands from the surface of an object, in the colors there.

**Limits** No combing and no guides. The viewport doesn't show hair. MaterialX can't describe it yet. The editor makes the strands of each object for itself, so copies with hair share their skin but not their hair.

## Steady animations

Frames of an animation are cleaned together. Each pixel's surface is looked up in up to three frames to each side and its light averaged, unless it differs by more than the noise. A lamp that is switched on at once shows less than 0.5% of the change in the frames beside it.

The samples go where a frame would still flicker, as the frames before tell. [`sampling_study`](../../../../crates/renderer/examples/sampling_study.rs) compared the ways on five scenes: soft shadows, fur, grass, glass and fog. The unit is a step of a screen with 256 of them, the root mean square over all pixels of how the error changes from frame to frame.

| Scene | Alone, as before | Even | By noise | By flicker, now used | Even in the same time | Knowing the errors |
| --- | --- | --- | --- | --- | --- | --- |
| Box | 0.93 | 0.71 | 0.63 | 0.56 | 0.56 | 0.54 |
| Fur | 5.83 | 5.71 | 5.35 | 4.18 | 5.47 | 3.81 |
| Grass | 5.28 | 3.96 | 3.72 | 3.61 | 3.40 | 3.51 |
| Glass | 1.84 | 1.25 | 1.09 | 0.91 | 0.99 | 0.89 |
| Fog | 1.05 | 0.77 | 0.79 | 0.77 | 0.67 | 0.70 |

These have the time of 16 even paths per pixel. The times come from pictures of 1280 × 720 on a laptop RTX 5090 that other programs used as well, so they are rough. Planning takes as long as several cheap paths: for soft shadows, even samples in the same time are as good, and for grass and fog they are better. Fur and glass gain. At 64 paths, soft shadows and grass gain nothing over even samples in the same time, and fur still a quarter.

**What a better guess could gain** A guess that knows the error of every pixel beforehand flickers 2% to 9% less. Choosing pixels by a trained model is therefore not worth it. The filter is where a model could help.

**Limits** Passes, light groups and adaptive sampling by a threshold are cleaned frame by frame. Jagged edges need samples, as the filter leaves them alone.

## Fog in the noise reduction

Fog scatters light to the eye that has nothing to do with the surface behind it. The filter used to mix both, and skipped fog before the sky. Now it cleans the light of fog by itself, on both devices and across the frames of an animation. With 16 samples, a block of fog is off by 0.009 instead of 0.058. The fog scene of the comparison above flickered by 1.77 before and by 0.77 after.

## Checks

| Claim | Check | Result |
| --- | --- | --- |
| A pixel holds an object for the share of time that it covers it | [Motion tests](../../../../crates/renderer/tests/motion.rs) | Passes on both |
| Blur is the average of pictures at single moments, for a mesh, a skeleton and the camera | The same tests, on both devices | Passes |
| White smoke vanishes in even light, thick, thin and uneven | [Volume tests](../../../../crates/renderer/tests/volume.rs) | Within 2% |
| Thick fog under a lamp is as bright as the solution of Chandrasekhar and van de Hulst | The same tests | 0.958 within 0.05 |
| Both devices show the same clouds | The same tests | Within 1% on average |
| White wax keeps all light, whether it goes 4 mm or 20 m | [Skin tests](../../../../crates/renderer/tests/skin.rs) | Within 2% |
| A thick body has its color | The same tests | Within 0.02 |
| Both devices show the same wax | The same tests | Within 0.01 |
| White hair vanishes in even light | [Hair tests](../../../../crates/renderer/tests/hair.rs), on both devices | Within 2% |
| Samples follow the density of the model | [Model tests](../../../../crates/renderer/src/bsdf/hair.rs) | Within 2% |
| Lamps and glowing shapes light hair alike | Hair tests | Within 6% |
| Both devices show the same hair, copied and moving | The same tests | Within 1% on average |
| Copies look like separate meshes: mirrored, stretched, glowing, glass, cut out, waxy and smoky | [Copy tests](../../../../crates/renderer/tests/copies.rs), on both devices | Passes |
| Sharing costs other scenes nothing | The reef, three turns each | 2.12 and 2.13 million paths a second |
| Scenes at rest keep their pictures and their speed | The reef, 1600 × 1000, three turns each | 2.49 and 2.52 million paths a second |
| Surfaces of an animation flicker less, moving and at rest | [Steady tests](../../../../crates/renderer/tests/steady.rs), on both devices | Less than half at rest |
| Fog loses its noise and keeps its light | [Volume tests](../../../../crates/renderer/tests/volume.rs), on both devices | A sixth of the error, light within 1% |
| Light that is switched on stays out of the frames before | The same tests | Within 2% of the change |
