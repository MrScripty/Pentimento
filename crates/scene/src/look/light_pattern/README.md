# Projected light

Spot and directional lights project a picture or the net of bright lines
under moving water. The file carries each picture. The renderer reconstructs
the caustics from sharpness. Point lights require a cube map and area lights
would require integrating the projector across the emitter. Neither exposes
a planar projector.

| File | Responsibility |
| --- | --- |
| `mod.rs` | Source identity, world-to-slide coordinates and validation |
| `slide.rs` | Decode and validate project images, compute transmitted colour |
| `caustics.rs` | Trace a periodic field of waves, deposit rays and filter the tile |
| `sampling.rs` | Evaluate projections in CPU pictures |
| `preview.rs` | Native texture arrays, drift, readiness and renderer extraction |
| `packed/` | Single-texture fallback, additional lights and browser grid |
| `hooks.rs`, `shaders/` | Integrate with Bevy and evaluate the projection |

A single native binding array holds eight images. If more are needed, the
renderer places the images and their mip levels in one texture and assigns
one record to each light. The high bit of a decal tag identifies a packed
record. The medium can occupy a preceding slot. Single-texture devices use
the lightmap sampler and address records through the light's decal index.

Water caustics keep the incident power of the lamp. Rays refract at a sum of
periodic waves. Every ray arrives somewhere on the tile, giving a mean of
one. Two differently oriented copies are blended across the surface to hide
repetition. The native worker and browser share the deposition order, filter
and shader coordinates. They reuse a tile across lights with the same
sharpness. Position, colour and drift changes leave the tile intact.

A slide uses linear filtering. A single projection clips at the edges and
blocks light outside the image. A tiled projection wraps. Smaller versions
reduce flicker on receding surfaces. See the [lighting checks](../../../../docs/plans/patterned-and-bounced-light/plan.md)
for commands and measurements.
