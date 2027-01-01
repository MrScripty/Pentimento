# Path tracing

Use the [standalone Rust crate](../crates/renderer/README.md) for in-memory scenes and linear pixels. Use the [JSON Lines worker](render-agent.md) to keep geometry and shaders loaded between agent requests. Native hosts can also embed the [C shared library](../bindings/c/README.md) and borrow linear outputs. All three use the same default integrator as the project command below. Open a saved editable EXR in the [Light Mixer](render-agent.md#interactive-light-mixer) for post-render adjustments.

## Rendering a saved project

The native `pentimento-render` command renders a still from a saved camera without starting an editor. It always traces paths, even when the project defaults to the viewport. It reads the project's lights, surroundings, exposure, lens, visible geometry and painted materials. Per-shot changes leave the project untouched.

![The ceramic material on a sphere beside clay, brass and porcelain objects](images/ceramic.png)

These commands were tested with Rust 1.99.1. Use `cargo +1.99.1` if your default toolchain is older. From the repository root, build the command and render the [studio project](../examples/rendering/studio.pentimento) with the [ceramic graph](../examples/rendering/ceramic.mtlx).

```sh
cargo build --locked --release -p pentimento-scene --features agent --bin pentimento-render
target/release/pentimento-render examples/rendering/studio.pentimento ceramic.png \
  --device cpu --material 1 examples/rendering/ceramic.mtlx --denoise
```

To render on a physical GPU and keep the passes for compositing, run

```sh
target/release/pentimento-render examples/rendering/studio.pentimento studio.exr \
  --device gpu --named-material 1 ceramic examples/rendering/ceramic.mtlx \
  --passes --samples 128 --noise 0.025 --denoise
```

Use a new output filename for each job. Existing files are protected. On success the command prints the selected device, resolution, actual camera path count, working and output spaces and destination. Use `--help` for argument syntax.

For repeated shots, replace the output filename with `--serve`. Each request can change the camera or sampling without reopening the project. The project geometry, animated pose, ground visibility and prepared lights are fixed at startup. The job’s `transparent` setting still controls the visible background. Restart the worker to resample a clip or pick up project edits.

## Choosing a device

* **CPU** is the default and works without a graphics adapter. Rendering uses Rayon across pixels. The editor, browser and existing agent commands also use the shared CPU integrator.
* **GPU** traces everything on the card: camera, surfaces, textures, lamps, surroundings, glowing meshes, glass, skin and the noise filter. The Render page, saved pictures and the render queue of the editors use it. In Rust, call `Renderer::gpu_progressive` for a picture that grows, or `Renderer::offline` for a finished one. MaterialX graphs, fog, the Halton sampler and adaptive sampling are refused with the reason. The [record of the GPU path](plans/production-renderer/reports/gpu-path.md) has speed, memory and agreement with the CPU.
* **GPU (hybrid)** is the path selected by `--device gpu` and `Renderer::render` with `RenderDevice::Gpu`. It uses wgpu compute to intersect batches of up to 65,536 camera, continuation and analytic shadow rays with the triangle hierarchy. Material evaluation, light sampling, further transparent layers, visibility to mesh lights and the environment, and file encoding run on CPU. Synchronization and readback can outweigh traversal savings, particularly with many lights or small batches.
* **GPU (resident Lambertian)** and **GPU (resident GGX)** are explicit options for diffuse, glossy and glass scenes. The GPU generates camera samples, traces all bounces and shadows, evaluates lighting, samples surface scattering, accumulates the film and optionally denoises it. The host prepares geometry, schedules cancellable batches, reads back the final film once, converts output primaries and encodes files.
* The command prefers a discrete adapter. Set `WGPU_ADAPTER_NAME` to a case-insensitive part of the device name to select another discrete or integrated adapter. Missing hardware, unsupported buffer sizes and device failures return errors. Software adapters are excluded. The scene must fit the device's storage buffer limits.

All GPU modes run the three full-frame scales of `Job.denoise` on the tracing device. Hybrid jobs prepare the guides on CPU and restore the original alpha after filtering. Resident jobs compute the guides and restore alpha on GPU. The saved camera's incremental filter remains a separate CPU operation.

### Resident diffuse scenes

Call `Renderer::render_diffuse_gpu` with `Job.device = RenderDevice::Gpu`, or send `render_diffuse_gpu` after loading an inline scene in the [worker](render-agent.md). For example, use a material such as `{"base_color":[0.5,0.25,0.75,1],"dielectric_f0":[0,0,0]}`. Base color is Lambertian reflectance. The general renderer retains some grazing dielectric reflection even at zero F0, so the two modes can produce different images. Unsupported requests return an error without switching integrators.

* Use the built-in `Lights` with a constant environment and up to 32 [point, directional, spot, disk or rectangle lights](resident-lights.md) in any combination. Each lamp has its own shadow setting. The last diffuse interaction still samples the visible sky at the bounce limit.
* Use opaque, lit materials with zero dielectric F0. Meshes may include vertex normals. Vertex colors, MaterialX bindings, emission, metallic reflection, transmission, coats, sheen and subsurface effects are unsupported.
* The supported map is `base_texture`. Supply a texture index and UVs on the mesh. The GPU applies `uv_transform` after barycentric interpolation and samples the full-resolution texture bilinearly, with repeat or edge clamping. Linear RGBA8, sRGB RGBA8 and signed ACEScg float texels enter the working space before filtering. Opaque shading ignores alpha and clamps reflectance to [0, 1] after multiplication by the base color.
* Use fixed sampling, at most 16 bounces and a pinhole or thin-lens camera. Transparent backgrounds are supported. Disable extra passes and `settings.denoise`. To use the native GPU filter set the top-level `denoise` flag.
* In addition to the triangle hierarchy, allow one storage binding of 48 bytes per triangle for normals and another of 16 bytes per pixel for the film. Filtering needs an additional binding of 48 bytes per pixel for statistics, plus separate 16-byte-per-pixel filter planes and readback. For example, a device limited to 128 MiB per binding can fit 1920 × 1080 statistics, while 3840 × 2160 statistics exceed that limit. These binding checks are separate from total memory availability.
* Resident tracing requires eight storage buffers per shader stage. The texture binding combines 16 bytes per referenced texel with 32 bytes per textured triangle. Meshes using the same texture index share one copy. Each texture dimension is limited to 8,388,608 texels for floating-point addressing.

### Resident GGX surfaces

For glossy dielectrics, glass or metals, call `Renderer::render_ggx_gpu` with `Job.device = RenderDevice::Gpu`. The same resident limits apply, with support for nonzero `dielectric_f0`, `body.reflections`, `metallic`, isotropic `roughness`, `transmission` and `ior`. For example, use `{"base_color":[0.8,0.52,0.25,1],"metallic":1,"roughness":0.32}` for a rough, warm-toned metal. The optional base texture modulates the metal's reflection color. The renderer rejects cutout or blend alpha, coats, sheen, subsurface effects, MaterialX bindings, volumes and other unsupported inputs.

The GPU uses visible GGX normal sampling and cosine sampling, weighted by their combined probability density. It evaluates Schlick Fresnel, height-correlated Smith masking and the CPU renderer's multiple-scattering compensation. The texture binding includes an additional 16 KiB table shared with the CPU model. Switching between the two resident integrators retains the triangle hierarchy and rebuilds the material buffers and specialized pipeline.

For clear tinted glass, start with `{"base_color":[0.8,0.95,1,1],"transmission":1,"ior":1.5,"dielectric_f0":[0.04,0.04,0.04],"roughness":0}`. Use opaque alpha. Increase roughness for a frosted surface. The GPU evaluates unpolarized Fresnel reflection adjusted to the material's normal-incidence reflectance. It samples reflected or refracted directions using visible microfacet normals and Snell's law, including total internal reflection. Transmission scales radiance by the squared ratio of incident to transmitted IOR. The base color and texture tint each entry into the material, independent of thickness.

* Each transmitted boundary consumes one bounce. Allow at least two bounces to see through a slab with front and back faces. A single oriented surface represents one interface. Model both faces to return to the original medium.
* For nested glass, start the camera in air and give each closed shell its own mesh with consistently outward normals. The [CPU, hybrid and resident GGX tracers](glass.md) track the surrounding IOR at each crossing. A first exit with no preceding entry assumes the camera starts inside a single material in air. An observed crossing out of stack order returns an error. Only boundaries encountered by sampled rays are checked.
* Point and directional shadows approximate glass with straight-line transmission. Each crossing attenuates the shadow by the nonmetallic transmission fraction, with tint on entry. The GPU returns an error if a shadow cannot advance or crosses more than 64 glass interfaces.

## Sampling a shot

| Option | Effect |
| --- | --- |
| `--size WIDTH HEIGHT` | Override saved pixel dimensions. The camera keeps its vertical field of view. |
| `--samples N` | Set the maximum independent paths per pixel. The float film accepts 1 through 16,777,216 samples. |
| `--seed N` | Repeat a sample stream. Pixel, seed and sample index determine the random stream independently of batch scheduling. Floating point and triangle-edge ties can differ across devices. |
| `--bounces N` | Set additional interactions. Zero retains camera visibility, emission and direct illumination. |
| `--transparent` or `--opaque` | Override background visibility. Transparent output omits the ground and background on primary rays. Reflections still see the surroundings. |
| `--clip ID NAME` | Sample a saved skeletal or shape animation on one object. Repeat for distinct objects. Unselected objects retain their poses. |
| `--seconds T` | Set absolute time for selected clips, light patterns and MaterialX time nodes. The default is zero. |
| `--noise F` | After at least 16 samples, stop a pixel when each linear RGBA channel's estimated standard error is at most F times its absolute mean, with a mean floor of 0.01. F must be positive and at most 1. |
| `--denoise` | Apply three scales of edge-aware à trous filtering to linear beauty. Guides include albedo, normal, depth, coverage and estimated noise. Alpha and the raw lighting passes are preserved. |
| `--passes` | Write 22 channels to EXR. This needs additional memory proportional to pixel count. |

Saved cameras default to incremental denoising. The native `--denoise` filter takes precedence when requested. For raw quality comparisons, disable denoising in the saved profile, omit `--denoise` and leave adaptive sampling off. Early stopping can miss rare bright paths and bias the image. Denoising can soften small details. Fixed sampling is the default.

## Color management

Select the space for light transport independently of the output primaries. To render and composite in [ACEScg](https://docs.acescentral.com/encodings/acescg/), run

```sh
target/release/pentimento-render examples/rendering/studio.pentimento ceramic-cg.exr \
  --material 1 examples/rendering/ceramic.mtlx --working-space acescg \
  --output-space acescg --passes
```

| Control | Effect |
| --- | --- |
| `--working-space rec709` or `acescg` | Choose linear Rec.709 or ACEScg (AP1, project default) for shading and light transport. Changing the working space can change the appearance of colored light on a colored surface. |
| `--output-space rec709`, `acescg` or `aces2065-1` | Choose scene-linear EXR primaries. The default is Rec.709. [ACES2065-1](https://docs.acescentral.com/encodings/aces2065-1/) uses AP0 for interchange. The writer includes chromaticities for the selected primaries and white point. |
| `--exposure-stops EV` | Adjust PNG exposure relative to the saved camera. A value of 1 doubles the light before the display curve. |
| `--tone none`, `neutral`, `aces`, `agx`, `filmic` or `reinhard` | Override the saved PNG display curve. Use `none` for clipping followed by sRGB encoding. |

The renderer converts between the Rec.709 and ACES white points using Bradford adaptation from [Crispen](../THIRD_PARTY_NOTICES.md). The conversion is built in. PNG requires Rec.709 output even when tracing in ACEScg. The `aces` display option uses Stephen Hill's approximation. For a specific ACES display transform, apply your OCIO configuration to the linear EXR downstream. Pentimento does not load OCIO configurations or certify ACES container conformance.

Adaptive sampling and denoising use the working space. Changing only the output space preserves the traced paths and filter decisions. Variance uses deviations in the selected output space. Imported panoramas retain signed ACEScg values. See [project color management](color-management.md) for input profiles, defaults and precision limits.

MaterialX color literals and untagged files default to `lin_rec709`. Unlabeled images with embedded profiles use the file encoding. Graph labels override it. Other supported labels include `srgb_displayp3`, `lin_displayp3`, `display-p3`, `lin_p3`, `adobergb`, `lin_adobergb`, `rec2020` and `lin_rec2020`. Use `srgb_texture` for encoded color images, `lin_ap1` or `acescg` for ACEScg and `lin_ap0` or `aces2065-1` for AP0. Mark data with `raw` or `data`. Alpha, scalars and vectors bypass color conversion.

## MaterialX

Use the persistent object ID from the [agent's scene inspection](agent-api.md). For example, object 1 in the studio is the large sphere. `--material ID FILE.mtlx` selects the sole material, or the sole surface when there is no material wrapper. `--named-material ID NAME FILE.mtlx` selects a named root element. Repeat for different objects. Each assignment replaces that object's surface for all rays, including reflections and shadows. Hidden or absent targets, duplicate bindings, missing UVs and unsupported operations in the selected graph cause errors.

Use `--image KEY FILE` for each image. For a graph with file prefix `textures/` and filename `wood.png`, supply `--image textures/wood.png assets/oak.png`. Only caller-supplied paths are opened. Image nodes use UV0, closest or linear filtering, and periodic, constant, clamp or mirror addressing. Unmarked data is linear. Mark color textures with `srgb_texture` for decoding before filtering. Float textures can carry radiance above one.

For a UDIM filename such as `ink.<UDIM>.exr`, supply each concrete tile with `--image ink.1001.exr textures/ink.1001.exr` and repeat for other tiles. The first ten columns begin at 1001 and the next row begins at 1011. At least one tile must be bound. An absent tile uses the image node's default value, or zero if omitted. Filtering stays within the selected tile.

The native compiler implements a **subset of MaterialX 1.38 and 1.39**. It resolves connected inputs, named graph outputs, interface defaults, channel outputs and locally defined single- and multi-output node graphs. It evaluates the compiled graph at intersections. The MaterialX SDK is unnecessary at runtime.

| Group | Supported examples and boundaries |
| --- | --- |
| Surfaces | `surfacematerial`, `standard_surface`, `surface_unlit` and numeric-to-unlit conversion. Selected OpenPBR 1.1, USD Preview Surface 2.6 and glTF PBR 2.0.1 ports map to the same BSDF. Base weight and color, metalness, specular weight, color, roughness and IOR, transmission weight and tint, coat weight and roughness, sheen weight, normal, opacity and emission. Emission uses scene white as the unit. Colored opacity becomes scalar coverage. |
| Geometry and textures | UV0, vertex color, position, normal, time, object and world transforms, tangent normal maps, `place2d`, `image` and `tiledimage`. |
| Math and color | Scalar, vector and color arithmetic, comparisons, remap, range, channel extraction and assembly, `separate2/3/4`, color correction, HSV operations, numeric mixes and compositing. |
| Patterns | Checkers, ramps, splits, tiled shapes, grid, crosshatch, noise, fractal and cellular patterns. Procedural noise uses the MaterialX Jenkins lookup3 lattice. See the [SDK coverage report](materialx-coverage.md) for differences. |

See the [node signatures](../crates/renderer/src/materialx/nodes.rs) and [executable examples](../crates/renderer/src/materialx/tests.rs) for exact input and type combinations. Documents are limited to 4 MiB, 16,384 XML nodes, 16 nested definitions, 32 aliases per port, 1,024 expanded nodes and 512 numeric registers. Unsupported features include external includes, arbitrary shader code, general closure mixing and custom BSDFs. Native jobs support static light graphs and [homogeneous media on closed convex meshes](volume.md). Scalar and vector MaterialX displacement move existing vertices and rebuild acceleration structures. Supply enough mesh resolution for the displacement frequencies. There is no MaterialX editor or persistent binding in the project format.

## Compositing

PNG stores straight-alpha sRGB after exposure and the display transform. EXR stores premultiplied scene-linear light in the selected gamut before exposure. Beauty, first, indirect, albedo and variance use the selected RGB coordinates. Alpha, normals, depth, coverage and sample count retain their data semantics. Regular EXR uses half floats. With `--passes`, EXR uses lossless 32-bit float channels and an unsigned integer sample count.

| Channels | Interpretation |
| --- | --- |
| `R G B A` | Beauty and alpha, with optional denoising on RGB |
| `first.R/G/B` | Camera segment, visible background or emission and illumination sampled at the first hit |
| `indirect.R/G/B` | Remaining path radiance. Adding this to `first` reconstructs the unfiltered beauty RGB. |
| `albedo.R/G/B`, `normal.X/Y/Z` | Mean base color and normalized mean world-space shading normal over camera hits |
| `Z` | Mean distance in metres from the sampled lens to a camera hit, zero for misses |
| `coverage`, `samples` | Fraction of camera samples that hit geometry, and actual paths traced for the pixel |
| `variance.R/G/B` | Unbiased sample variance of unfiltered radiance for fixed sampling, zero with one sample |

## Frame light maps

Capture one camera-resolution, scene-linear OpenEXR through the [Rust crate](../crates/renderer/README.md#relight-or-bake) or the [worker](render-agent.md#relighting-a-camera-frame). A 1920 × 1080 job produces a 1920 × 1080 image. The worker can also open a saved project with `pentimento-render project.pentimento --serve`. To test the full-resolution workflow with an inline scene, run the [two-panel example](../examples/rendering/relight.py).

```sh
python3 -B examples/rendering/relight.py target/release/pentimento-render-agent
```

The capture disables both filters and stores each source's contribution on the same paths as the unfiltered beauty. The mixer can mute lights, change their color or intensity, scale direct and indirect contributions and adjust exposure. It works in the original rendering primaries before transforming to the requested output space. Neutral settings return the original beauty. Each pixel uses its actual sample count with adaptive rendering.

| EXR channels | Contents |
|---|---|
| `R G B A`, `raw.R/G/B` | Mixed beauty, unchanged alpha and original beauty RGB |
| `lamp_N.direct.R/G/B`, `lamp_N.indirect.R/G/B` | One pair per analytic light in sampling order, starting with zero |
| `environment`, `emission` | The same pair for sky and mesh emission, including directly visible sources |
| `fixed.R/G/B` | Foreground canvas and haze contributions |
| `albedo.R/G/B`, `normal.X/Y/Z`, `position.X/Y/Z`, `Z` | Mean surface color, world-space shading normal and hit position, and distance from the lens |
| `coverage`, `samples` | Hit fraction and paths traced |
| `CryptoObject`, `CryptoMaterial`, `CryptoAsset` | Three full-float RGBA layers per category, up to six ranked ID and coverage pairs |

Source planes retain the original gains. Adding all direct and indirect planes to `fixed` reconstructs `raw` within floating-point rounding. Direct means recorded at camera path depth zero. Continuation hits go into indirect, including a continuation that reaches an emitter. This split follows path depth and sampling technique. Use both planes when adjusting a light.

The [Cryptomatte](https://raw.githubusercontent.com/Psyop/Cryptomatte/master/specification/cryptomatte_specification.pdf) manifests distinguish meshes by name and ID. Each input mesh currently represents one asset. Materials use their scene slot or the overridden mesh ID. The coverage accounts for antialiasing and sampled cutout opacity. The in-memory frame separately retains source contributions for each first-hit mesh, even where several meshes share a pixel. Object adjustments apply to that receiver only. The EXR preserves the resulting beauty and the original aggregate source layers. A saved EXR alone cannot reproduce every mixed-pixel receiver edit.

Moving a source, changing its shape or altering visibility, materials or geometry requires a new capture. Named groups can share intensity, tint, temperature, direct and indirect weights and enablement. See the [worker examples](render-agent.md#relighting-a-camera-frame). Individual emissive meshes, separate diffuse and specular gains, deep output and an editor mixer remain open. For a texture that stays on the model when the camera moves, use [UV baking](baking.md).

## Implementation and limits

The [project adapter](../crates/scene/src/export/tracer/shot.rs) exposes `RenderOptions::prepare_file`, `RenderOptions::render_file`, `RenderDevice`, `RenderReport` and compiled `MaterialX` bindings through `pentimento_scene` with the `atmosphere` feature. Use the `agent` feature set for full project reconstruction. The progress callback receives completed rows and total rows. Return false to cancel between batches before publication.

The integrator uses GGX visible-normal sampling, Smith masking, rough reflection and refraction, total internal reflection and Russian roulette. Explicit area-weighted mesh emitters and importance-sampled surroundings use multiple importance sampling with continuation paths. Coat and sheen are approximations. Analytic light shadows use straight tinted attenuation through glass. The camera medium does not provide general volumetric path tracing. The command samples one instant per job and does not integrate shutter motion.

Linux hardware tests cover NVIDIA RTX 5090 Laptop and Intel integrated graphics. The [verification plan](plans/production-renderer/plan.md) tracks remaining graph conformance, workflow and performance work. Commercial renderer parity remains unverified.

## Repeating the device comparison

With Python and Pillow installed, run the following command on an idle machine with a hardware adapter.

```sh
python3 tests/agent/render_devices.py target/release/pentimento-render --runs 3
```

The script alternates CPU and GPU jobs using the studio project, ceramic graph, 384 × 224 pixels and 16 paths per pixel. It times each process from launch through PNG publication, so the median includes project loading, GPU initialization and encoding. It reports mean and maximum absolute differences in RGB display levels for the last pair. Override `--width`, `--height` and `--samples` for a larger shot. For a scene-linear comparison use the EXR hardware test in the verification plan.

For the resident path, build the release worker and run the standard-library Python benchmark. To select a second adapter, repeat the Python command with `WGPU_ADAPTER_NAME=Intel` or another matching name.

```sh
cargo build --locked --release -p pentimento-renderer --bin pentimento-render-agent
python3 tests/agent/render_diffuse.py target/release/pentimento-render-agent --runs 3
```

This benchmark checks linear RGBA pixels against the analytic response of a half-shadowed receiver and three diffuse bounces between parallel panels. The two scenes have only two triangles each. It compares the general CPU integrator and the resident Lambertian GPU integrator, with separate tolerances for their different reflectance models. After the first image warms each device, the benchmark alternates requests and measures median elapsed time through the worker's statistics reply. The timing includes final readback and statistics, excludes scene loading and file encoding, and counts camera paths regardless of their length. Use `--denoise` to include native filtering. These timings describe the two fixtures only.
