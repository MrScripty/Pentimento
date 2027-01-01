# Glossy studio qualification

The [qualification script](../tests/agent/gpu_qualification.py) traces one scene on the processor and on each graphics card with the same [render agent](render-agent.md) executable, and compares time and accuracy. No Python packages beyond the standard library are required.

```sh
cargo +1.99.1 build --locked --offline --release -j 2 -p pentimento-renderer --bin pentimento-render-agent
python3 -B tests/agent/gpu_qualification.py target/release/pentimento-render-agent --adapter NVIDIA --adapter Intel
```

Use one `--adapter` per device, with a unique substring of its name. Omit both flags to use the default GPU or `WGPU_ADAPTER_NAME`. The script verifies the device reported by each job. A CPU-only build or an unavailable adapter fails the check.

## Workload

Two smooth spheres stand on a rough floor in front of a wall. One sphere is a warm metal with roughness 0.26, the other a blue dielectric with roughness 0.33. The scene has 4,420 triangles. A rectangular key light and a disk fill cast soft shadows. A dim constant environment contributes to the glossy reflections. The [lighting guide](lamps.md) describes sampling and visibility.

The default camera is 512 × 288 with a 30° vertical field of view. Each test frame traces eight samples per pixel with seed 73, or 1,179,648 camera paths, and permits two secondary bounces. Sampling is fixed. Both denoisers are off. All comparisons use scene-linear Rec.709 RGB.

Each row starts a separate worker and loads the scene before timing. **Cold** measures the first `stats` request including any lazy device initialization, pipeline creation and scene upload. Driver caches can persist across processes. **Warm** is the median of the next three identical requests. Times include film readback and the worker reply but exclude process startup, scene preparation during load, file encoding and sending full images through the pipe. Throughput counts primary camera paths only.

## Accuracy checks

An extra untimed `rgba32f` frame from each worker supplies full-resolution pixels. The script checks finiteness, opaque alpha, camera path count, reported resolution and agreement between raw and timed means. It compares each frame with a separate 32-sample CPU render using seed 1024. This is a noisy reference. Mean absolute error (MAE) and root mean square error (RMSE) include Monte Carlo noise in both images. Both metrics cover all RGB channel values, without tone mapping or clipping.

The script rejects a frame if any channel mean differs from its reference by over 3%. GPU MAE and RMSE must each stay within 1.5 times the corresponding eight-sample CPU error. The card draws other random numbers than the processor. These thresholds are regression checks for the default shot and sample count.

## Measured run

On 1 January 2027 the script passed on Linux 7.0.0-31 with an Intel Core Ultra 9 275HX, NVIDIA GeForce RTX 5090 Laptop GPU and Intel Graphics (ARL). Other programs used the same machine. Warm ranges show how much timings varied.

| Device | Cold (s) | Warm median (s) | Warm range (s) | Million camera paths/s |
| --- | ---: | ---: | ---: | ---: |
| CPU | 1.50433 | 1.42207 | 1.40809–1.46858 | 0.830 |
| NVIDIA | 15.12029 | 0.05769 | 0.05375–0.06309 | 20.447 |
| Intel | 2.89312 | 2.02536 | 1.98651–2.09882 | 0.582 |

The first picture on a card includes compiling its shader, which drivers keep for the next start. The path tracer that was limited to GGX surfaces took 0.047 s on NVIDIA and 0.189 s on Intel. The general one that replaced it takes every scene, and is much slower on Intel graphics. Use the processor there.

The reference mean RGB was (0.168284, 0.134861, 0.109561). Errors are against that reference.

| Device | MAE | RMSE | Largest relative channel mean difference |
| --- | ---: | ---: | ---: |
| CPU | 0.0212224 | 0.0755892 | 0.2349% |
| NVIDIA | 0.0213664 | 0.0747496 | 1.0031% |
| Intel | 0.0213920 | 0.0747543 | 1.0676% |

These measurements cover one small glossy studio scene without graphs, glass, fog, textures or filtering. The [record of the GPU path](plans/production-renderer/reports/gpu-path.md) has a large scene.
