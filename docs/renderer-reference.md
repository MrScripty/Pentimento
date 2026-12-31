# CPU reference check against Cycles and Open Image Denoise

[The optional test](../tests/agent/reference_cycles.py) compares a direct-light render from the standalone Pentimento worker with Blender Cycles and an independent calculation of irradiance. A second check sends the same four-sample Pentimento signal through two denoisers.

## Reproduce

The recorded run used Linux x86-64, CPython 3.11, Blender's `bpy` 4.3.0 wheel, its bundled Open Image Denoise 2.3.0 and NumPy 1.26.4. Run the test in a separate Python process. It resets the in-process Blender scene and uses temporary EXRs. No models or images need to be downloaded.

```sh
cargo +1.99.1 build --locked --profile ci -p pentimento-renderer --no-default-features --bin pentimento-render-agent
python3.11 -m venv target/cycles-reference
target/cycles-reference/bin/python -m pip install bpy==4.3.0 numpy==1.26.4
RAYON_NUM_THREADS=6 OPENBLAS_NUM_THREADS=1 target/cycles-reference/bin/python tests/agent/reference_cycles.py target/ci/pentimento-render-agent
```

The script prints JSON after Blender's log. It checks for finite opaque pixels, direct-light relative L1 error below 5% and reduced RMSE after each filter. These checks apply only to this fixture. It also requires an exact pixel match when the Blender denoise node is bypassed.

## Scene and measurement

Both CPU cameras look down the negative Z axis from Z = 2 with a 50° vertical field of view and a 96 × 64 box-filtered image. The only visible surface is a diffuse wall at Z = 0. Its linear Rec.709 reflectance is (0.7, 0.45, 0.2). Pentimento uses a MaterialX `oren_nayar_diffuse_bsdf` at zero roughness and Cycles uses a zero-roughness Diffuse BSDF.

Behind the camera, a rectangular blocker at Z = 2.3 casts a soft shadow from a parallel rectangular emitter at Z = 3.5. Its radiance is 25 in every channel. Both worlds are black, with no indirect bounces or adaptive sampling. The test reads raw float RGB from the worker and linear 32-bit EXR from Blender. It reverses Blender's bottom-up row order. There is no fitted scale, display transform, cropping or image registration.

For each point on the wall, the independent reference projects the blocker onto the light and clips that projection to the emitting rectangle. It subtracts the blocked projected solid angle from the full one, then multiplies by the emitter radiance and the wall reflectance divided by π. Each rectangle integral is analytic. Each pixel footprint is approximated with a uniform 4 × 4 grid.

## Recorded results

All metrics include every RGB component. Bias is the signed mean of the first image minus the second. Relative L1 divides the sum of absolute errors by the sum of absolute reference components.

| Comparison | RMSE | Bias | Relative L1 |
| --- | ---: | ---: | ---: |
| Pentimento vs Cycles, 256 samples per pixel each | 0.010813 | +0.000100 | 2.6623% |
| Pentimento 256 vs integral | 0.010432 | +0.000136 | 2.5736% |
| Cycles 256 vs integral | 0.002773 | +0.000036 | 0.6618% |
| Pentimento 4 vs integral | 0.083688 | +0.000291 | 20.9832% |
| Pentimento 4, native filter vs integral | 0.007632 | −0.000183 | 1.8134% |
| Pentimento 4, Blender OIDN vs integral | 0.007625 | −0.001376 | 1.8492% |

The worker binary in this run had SHA-256 `41a0f1015c4f04f48de3eec393e0f50875d188853bc300b5f6c43d756e62fd69`. Rebuilding can change this identifier.

Cycles had lower error against the integral at the same sample count. Both filters reduced error substantially on the smooth shadow gradient. The native filter used Pentimento's albedo, normal, depth, coverage and variance guides. Blender's compositor Denoise node used HDR color alone. The unequal guides and single smooth surface make this a limited comparison. The test does not assess detail retention, animation stability, speed, GPU rendering, indirect lighting, glass, volumes or general renderer equivalence.

## Rotated Halton test

Append `--sampler halton` to the Python command to repeat the same shot with 16 low-discrepancy dimensions. At 256 samples the relative L1 error against the integral fell from 2.5736% to 0.9907%, with RMSE 0.004139. Relative L1 against Cycles was 1.1931%. At four samples the raw RMSE increased from 0.083688 to 0.084742. These comparisons keep the same pixel filter, seed, camera and lighting. They use one randomized shift per pixel and dimension, so the results depend on the seed.
