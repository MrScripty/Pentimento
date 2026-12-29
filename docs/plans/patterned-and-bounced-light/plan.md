# Patterned light, water and bounced light

Spot and directional lights can project pictures or moving caustics. Water
and haze change the colour and brightness of the scene with distance. The
camera can preview one diffuse bounce. All three settings are editable after
a project round trip.

## Use the tools

1. Add a spot light and choose **Pattern → Light under water**, or choose
   a PNG, JPEG or WebP image. Adjust size, turn, strength and drift. Switch
   on **Repeat the picture** for a tiled slide. A single picture stays still.
2. Choose a water or haze preset in **Water and haze**. The native passes
   and how they handle transparent surfaces are described in the
   [medium notes](../../../crates/scene/src/look/medium/README.md).
3. Turn on **Camera → Bounced light**. A new grid starts with 16 probes on
   the longest axis, 64 rays per probe and strength 1. Raise resolution to
   follow smaller shapes. Increase rays to reduce sampling noise. Set strength
   to zero to see the surroundings with occlusion alone. Turning it off
   releases the grid.
4. Use the [agent API](../../agent-api.md) to edit the same settings or
   sample a position with `probe`. The path tracer integrates its own light
   paths. Its bounce count and seed belong to the render profile.

## What gets saved

The project carries the original light settings and the decoded slides.
Lights sharing a slide can use one copy. Native texture bindings, water
tiles, the motion clock, the shadow maps and the irradiance grid are derived
state. New, Open, undo and redo invalidate affected caches.

The eight texture bindings of a Bevy decal array only select a preview
strategy. More distinct images share one packed texture. On devices without
arrays the material lightmap binding holds the texture. Its world-space
coordinates leave the paint UVs untouched. If the allocation exceeds a
device limit, the renderer reports the required dimensions.

## Diffuse lighting

The [bake](../../../crates/scene/src/export/tracer/indirect.rs) uses the
renderer's triangle index and current geometry. It keeps thin surfaces and
sculpt chunks. The ground receives light, but a large floor does not dilute
the probe density around the artwork. Hits sample emitted light and diffuse
response to the scene's direct lights. Misses sample the surroundings.
Moving caustics contribute their mean power. A picture contributes its
mean linear colour. The direct light still shows the detailed projection.

Each probe holds six directional samples. Interior probes inherit nearby
exterior samples. The fragment shader uses six clearances to reject
neighbours across walls. A point outside the grid receives the ordinary
environment light. This keeps the rest of the floor visible.

Desktop builds calculate on a cancellable worker. A rehearsal camera
prepares the new shader before presentation. WebAssembly processes groups
of rays between input frames and puts the same samples in a 2D texture.
Changes to geometry, lights and sampling queue a replacement after 160 ms.
Moving the camera leaves the grid intact. When memory allows, the integrator
retains separate values for the sky and reflected light. The extra six RGB
values per cell take 72 bytes during calculation. A strength adjustment can
then reweight the reflected term and encode the texture without tracing
another ray. A combined grid still works if the second allocation fails.
Switching off the grid or replacing the scene releases the saved samples. The volume and the browser texture use the
[same interpolation](../../../crates/scene/src/look/bounce/visibility.wesl).

## Repeatable evidence

The following checks use the editor commands and real rendered pixels.
The measurements are examples from Linux and an RTX 5090 Laptop GPU.
They are sensitive to the hardware, build profile and shader cache.

| Check | Observed result |
| --- | --- |
| Closed room with 4 cm walls | Zero pixels with a light increase above 0.001, peak 0.000521 |
| Open still life | 7,487 brighter pixels, with the sky contribution preserved outside the grid |
| Four million triangles, 768 probes, release build | Scene capture 8 ms, worker 445 ms, peak process RSS 496,692 KiB |
| Twelve independent slides | Black slides block every lamp. Each tested white slide passes 1/12 of the total. The test returns to eight slides. |
| Isolated Chromium with software WebGL at resolution 24 and 96 rays per probe | Changing strength from zero to 3.5 brightened 2,915 pixels above the threshold. Restoring 3.5 reproduced the first image exactly. Switching off restored the exact starting frame. |

In a full Chromium run on Linux, the first grid took 7.74 seconds after
setting the parameters. Strength changes to zero and back to 3.5 took 1.58
and 1.55 seconds until the UI reported readiness. A separate run before
reuse took 23.75 seconds for the first adjustment under a different CPU
load. Compare the images and the logged `Light grid` times together.
The Rust test `a_strength_change_matches_retracing_without_the_optional_cache`
also compares each probe at three strengths against the memory fallback.

Run the GPU tests with a working adapter. Use
`PENTIMENTO_TEST_SINGLE_TEXTURE=1` to exercise the fallback on a device
that also supports texture arrays.

```sh
cargo test --locked -p pentimento-scene --all-features --lib look::tests::
cargo test --locked -p pentimento-scene --all-features --lib look::area_shadows::tests::patterns:: -- --ignored --test-threads=1 --nocapture
cargo test --locked -p pentimento-scene --all-features --lib look::area_shadows::tests::bounce:: -- --ignored --test-threads=1 --nocapture
cargo test --locked -p pentimento-scene --all-features --release --lib four_million_triangles -- --ignored --nocapture
```

The [browser checks](../../../tests/browser/camera.mjs) compare the actual
viewport before and after changes. See the [web build instructions](../../releases.md#web-distribution).
