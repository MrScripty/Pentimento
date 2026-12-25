# crates/scene/src/look/medium

## Purpose
Water or air between the camera and the objects. It takes light away with distance, by colour, scatters light in, shows shafts of light and shadow, and carries fine particles.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | Brings the settings to the camera and to transparent materials, and checks them. |
| `pass.rs` | The passes of the renderer and their place within a frame. |
| `shaders/medium.wesl` | What the medium does to light between two places. Shared by the passes and materials. |
| `shaders/pass.wesl` | Gathers light of lamps on the way, and changes the picture by its depth. |
| `shaders/specks.wesl` | Particles from a number each. |
| `shaders/over.wesl`, `shaders/sunlight.wesl` | Added to the engine's shaders of materials and lights. |
| `tests.rs` | Numbers and limits. Pictures are tested in `../area_shadows/tests/medium.rs`. |

## Problem
Distance is hard to see in a picture with clear air, and a scene under water needs red light to go first. A floor that ends somewhere has to join its horizon.

## Constraints
- Nothing is spent while there is no medium, and no object vanishes when it is switched on or off.
- Edges that are smoothed with several samples for each pixel must not get bright rims.
- Patterns of lights have to be seen in the water as they are on the ground.
- Colours, tone mapping, the blur of a lens and saved pictures have to stay right.

## Decision
The order within a frame is:

1. Opaque objects, then whatever others draw before the engine's `main_transparent_pass_3d`, such as the sky or a blur for skin.
2. The medium: light of lamps gathered at half the size and softened, then for each sample of a pixel what is there is multiplied by what is left of it, and the light of the medium is added.
3. Transparent objects. They leave no depth, so their material sends their light through the medium by their own distance. Lines and handles stay clear.
4. Bloom and the blur of a lens.
5. Particles, each blurred by its own distance.
6. Tone mapping.

Where nothing is, the medium is endless. A floor far away and the background then have the same colour, which is that of the surroundings, blurred and tinted, in the direction of the view.

Light of the surroundings takes on the colour that remains. A colour of its own is what the water shows far away without lamps, and lamps take on its hue only, so that shafts are seen in dark water too.

A light turns toward the camera by the Henyey-Greenstein function. Steps on the way are close together where light still comes through, at another part of a step for each of sixteen neighbours. Shadow maps and `light_pattern` tell what arrives at each step.

The engine has no name for the places before transparent objects and before tone mapping that is after the sky and the lens. `take_places` exchanges the two systems for the same with ours in front, joined into one. Orders that others gave relative to the engine's systems still hold.

## Alternatives Rejected
- The engine's `DistanceFog`: one density and colour for all of it unless every pixel of every material pays, no shadows in it, and other programs for every object when it is switched on.
- The engine's `VolumetricFog`: one density for all colours, a box with sides, at full size, and it does not read patterns of lights.
- One pass over the finished picture: glass and what is behind it would get the same distance.
- Particles before the blur of a lens: it would blur them by the distance of what is behind.

## Invariants
- `Numbers` in `mod.rs`, `Medium` in `medium.wesl` and the entry read in `over.wesl` have the same order.
- With shafts at zero and at one the medium has the same light where no shadow falls.
- Particles have the same places in the viewport and in a saved picture, and stand still without drift.
- What is transparent in a saved picture stays so. The medium is then seen only before objects.

## Known Limits
- Light loses nothing on its way from a lamp to the objects, so the brightness of a scene does not change with the depth of its water.
- Transparent objects show the glow of lights in the medium before them, but no shafts.
- Point and spot lights light the medium only while it shows shafts, and area lights never do.

## Measured
At 1920 by 1080 on a GeForce RTX 5090 for laptops, with one directional light, caustics and 24,000 particles: 0.04 ms without shafts and 0.16 ms with them, 0.20 ms and 0.30 ms with four samples for each pixel, and 0.02 ms for the particles. Nothing is drawn while it is off. `the_time_that_water_takes` prints these.

## Revisit Triggers
- Bevy's volumetric fog reads patterns of lights and has a density for each colour.
- Bevy names the places before transparent objects and after the lens.

## Dependencies
- `../light_pattern/` for its table and shader functions, `../area_shadows/engine.rs`, which changes the engine's shaders.

## Related ADRs
None.
