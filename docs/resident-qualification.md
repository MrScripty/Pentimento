# Glossy studio qualification

The [qualification script](../tests/agent/resident_qualification.py) runs a single scene through the general CPU integrator, hybrid GPU traversal and the fully resident GGX integrator. All three use the same [render agent](render-agent.md) executable. No Python packages beyond the standard library are required.

```sh
cargo +1.99.1 build --locked --offline --release -j 2 -p pentimento-renderer --bin pentimento-render-agent
python3 -B tests/agent/resident_qualification.py target/release/pentimento-render-agent --adapter NVIDIA --adapter Intel
```

Use one `--adapter` per device, with a unique substring of its name. Omit both flags to use the default GPU or `WGPU_ADAPTER_NAME`. The script verifies the device reported by each job. A CPU-only build or an unavailable adapter fails the check.

## Workload

Two smooth spheres stand on a rough floor in front of a wall. One sphere is a warm metal with roughness 0.26, the other a blue dielectric with roughness 0.33. The scene has 4,420 triangles. A rectangular key light and a disk fill cast soft shadows. A dim constant environment contributes to the glossy reflections. The [lighting guide](resident-lights.md) describes sampling and visibility.

The default camera is 512 × 288 with a 30° vertical field of view. Each test frame traces eight samples per pixel with seed 73, or 1,179,648 camera paths, and permits two secondary bounces. Sampling is fixed. Both denoisers are off. All comparisons use scene-linear Rec.709 RGB.

Each row starts a separate worker and loads the scene before timing. **Cold** measures the first `stats` request including any lazy device initialization, pipeline creation and scene upload. Driver caches can persist across processes. **Warm** is the median of the next three identical requests. Times include film readback and the worker reply but exclude process startup, scene preparation during load, file encoding and sending full images through the pipe. Throughput counts primary camera paths only.

## Accuracy checks

An extra untimed `rgba32f` frame from each worker supplies full-resolution pixels. The script checks finiteness, opaque alpha, camera path count, reported resolution and agreement between raw and timed means. It compares each frame with a separate 32-sample CPU render using seed 1024. This is a noisy reference. Mean absolute error (MAE) and root mean square error (RMSE) include Monte Carlo noise in both images. Both metrics cover all RGB channel values, without tone mapping or clipping.

The script rejects a frame if any channel mean differs from its reference by over 3%. GPU MAE and RMSE must each stay within 1.5 times the corresponding eight-sample CPU error. Hybrid tracing shares the CPU sampler, so its MAE against the same-seed CPU frame must also stay within 10% of the CPU error against the reference. Resident GGX uses a separate sample sequence. These thresholds are regression checks for the default shot and sample count.

## Measured release run

On 30 December 2026, the command above passed on Linux 7.0.0-31 with an Intel Core Ultra 9 275HX, NVIDIA GeForce RTX 5090 Laptop GPU and Intel Graphics (ARL). This build used the original independent sampler. Other builds ran on the same host. Warm ranges show how much timings varied. The worker's SHA-256 was `329322ec024def0739318be408f11bd230e28d8ccb54db38bf4d10bb7efb2ee1`.

| Path | Cold (s) | Warm median (s) | Warm range (s) | Million camera paths/s |
| --- | ---: | ---: | ---: | ---: |
| CPU | 4.46783 | 1.57859 | 1.31390–2.89722 | 0.747 |
| NVIDIA hybrid | 4.14970 | 2.83712 | 2.44194–3.04875 | 0.416 |
| NVIDIA resident GGX | 0.69573 | 0.04670 | 0.03865–0.05467 | 25.259 |
| Intel hybrid | 4.64626 | 4.35664 | 4.22956–4.41121 | 0.271 |
| Intel resident GGX | 0.62405 | 0.18862 | 0.18630–0.19353 | 6.254 |

The reference mean RGB was (0.168284, 0.134861, 0.109561). The first three numerical columns below compare against that reference. The last compares against the eight-sample CPU frame.

| Path | MAE | RMSE | Largest relative channel mean difference | Same-seed CPU MAE |
| --- | ---: | ---: | ---: | ---: |
| CPU | 0.0212224 | 0.0755892 | 0.2349% | 0 |
| NVIDIA hybrid | 0.0213827 | 0.0755781 | 0.8035% | 0.0011440 |
| NVIDIA resident GGX | 0.0214981 | 0.0765765 | 1.0768% | 0.0264629 |
| Intel hybrid | 0.0213796 | 0.0755743 | 0.8112% | 0.0011521 |
| Intel resident GGX | 0.0215021 | 0.0765812 | 1.0707% | 0.0264622 |

Both resident paths had lower warm median times than CPU on this fixture. Both hybrid paths were slower than CPU. Hybrid uses CPU shading and repeated GPU traversal batches for camera, continuation and shadow rays. Each batch requires synchronization and readback. These measurements cover one small glossy studio scene, with no MaterialX graphs, glass, volumes, textures or filtering. The remaining channel mean differences warrant higher-sample comparisons before drawing conclusions about convergence.
