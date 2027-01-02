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
* **GPU** traces everything on the card: camera, surfaces, textures, MaterialX graphs, lamps, surroundings, glowing meshes, glass, skin, fog and the default noise filter. The command takes it with `--device gpu`, and the editors use it for the Render page, saved pictures and the queue. In Rust, call `Renderer::render` with `RenderDevice::Gpu` for a finished picture, or `Renderer::gpu_progressive` for one that grows. The [record of the GPU path](plans/production-renderer/reports/gpu-path.md) has speed, memory and agreement with the CPU.
* Each device has random numbers of its own, so the noise of two pictures differs while their light is the same. Compare means or many samples.
* The command prefers a discrete adapter. Set `WGPU_ADAPTER_NAME` to a case-insensitive part of the device name to select another discrete or integrated adapter. Missing hardware, unsupported buffer sizes and device failures return errors. Software adapters are excluded. The scene must fit the device's storage buffer limits.

The separate `--denoise` filter, `Job.denoise` in Rust, runs on the CPU for both devices.

A scene with MaterialX graphs or fog gets a shader of its own, which takes some seconds to compile the first time. Scenes without them don't pay for either. See [lamps](lamps.md) for lights of inline scenes and [glass](glass.md) for nested solids.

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
| `--noise F` | Stop a pixel when each linear RGBA channel's estimated standard error is at most F times its absolute mean, with a mean floor of 0.01. The error is looked at after 16, 24, 32, 48, 64 and so on samples, and no earlier than 16 / F^0.3. F must be positive and at most 1. |
| `--denoise` | Apply three scales of edge-aware à trous filtering to linear beauty. Guides include albedo, normal, depth, coverage and estimated noise. Alpha and the raw lighting passes are preserved. |
| `--passes` | Write 22 channels to EXR. This needs additional memory proportional to pixel count. |

Saved cameras default to incremental denoising. The native `--denoise` filter takes precedence when requested. For raw quality comparisons, disable denoising in the saved profile, omit `--denoise` and leave adaptive sampling off. Early stopping can miss rare bright paths. In a test scene with polished metal, F = 0.02 took a fifth of the paths and was 0.9% too dark. Denoising can soften small details. Fixed sampling is the default.

## Motion

`Mesh::copy_of` names another mesh whose shape this one has too, at its own place and
with its own material. The shape takes memory once however many copies there are. A copy
brings no arrays of its own, and neither it nor the mesh it copies can have `moves`.

A `Mesh` can hold later shapes in `moves`, each with a transform, positions and
normals. They are spread evenly over the time that the shutter is open, and the last
one is where the mesh is when it closes. Between two of them everything moves in
straight lines, so a turn takes more of them. `View::end` does the same for the
camera. Each path draws one moment, and everything that it meets is where it is then.

A moving mesh has one search tree, whose boxes hold all of its shapes. Long ways
therefore cost time. Lamps, volumes, probes and light maps use the moment at which the
shutter opens. A moving mesh can't be displaced by its material.

## Animations without flicker

`Steady` takes the noise out of the pictures of an animation together. Hand it each
picture with `Steady::trace` and ask for finished ones with `Steady::next`.

What a pixel shows of a surface is looked up in up to three pictures before and after,
wherever the surface is there. Its light is averaged with theirs, unless both differ by
more than their noise. Shadows, mirrors and lamps that change therefore stay sharp in
time. The filter for single pictures then takes out what is left.

The samples are not the same for all pixels. The pictures before tell how much each
surface would flicker on a screen behind the filter, and how long its paths take. Edges,
soft shadows, hair and fog get more samples then, and even surfaces and the sky fewer. A
picture takes about as long as with the same number everywhere. Every pixel gets at least
a quarter of the average and at most 16 times as much. Before the first picture a small
one is tried out. The samples of a picture never decide about itself: pixels that missed
a lamp by chance would look certain and stay too dark. Give each picture another `seed`,
or all have the same noise.

The example `sampling_study` compares ways to spread the samples, by numbers and as
animations beside each other.

Both devices can trace them. Passes and groups of light are not steady yet.

## Hair

`Mesh::strands` turns the positions of a mesh into points of hair, fur or grass. It tells
how many points each strand has and how thick it is at them. Strands have their own
coordinates, colors and `moves`, and can be copied. They go straight from point to point,
but their shading goes around the bends.

Light in a strand follows
[Chiang et al. 2016](https://doi.org/10.1111/cgf.12830): mirrored by the surface, through
the strand, mirrored once inside, and all other ways. The base color is that of a thick
bundle, `roughness` that along a strand, and `Material::hair` holds the roughness around
it and the tilt of its scales. Hair has an `ior` of 1.55. Everything else of a material
says nothing about strands. They can't have a MaterialX graph, give off light, hold fog
or receive a bake.

## Fog, smoke and clouds

`Material::fog` fills a closed, convex mesh with a medium: absorption, scattering and
light per metre, and the direction of scattering after Henyey and Greenstein. A
MaterialX volume does the same. `Mesh::density` scales all of them by values at the
centers of cells in the box around the mesh. Up to 16 such meshes may overlap.

Density only makes the way through the medium longer or shorter, so light is lost by
the exact law for even fog. The amount on the way is summed with one look for each cell,
without chance. Each segment lights one place, chosen by what scatters there, and the
path goes on from it or behind the fog. At the first segment both are followed, so that
thin fog adds no grain to what lies behind. Scattering doesn't count as a bounce. With
a limit of zero bounces, light is scattered once.

The noise reduction keeps the light that fog before the first surface scatters to the eye
apart from that of the surface, and cleans both. Fog behind glass or in a mirror counts as
light of the glass or the mirror.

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
| Surfaces | `surfacematerial`, `standard_surface`, `surface_unlit` and numeric-to-unlit conversion. OpenPBR 1.1, USD Preview Surface 2.6, glTF PBR 2.0.1 and Disney Principled. Mixtures and layers of any surfaces and of most BSDF nodes. The [coverage page](materialx-coverage.md#surface-semantics) lists the inputs. Emission uses scene white as the unit. Colored opacity becomes scalar coverage. |
| Geometry and textures | UV0, vertex color, position, normal, time, object and world transforms, tangent normal maps, `place2d`, `image` and `tiledimage`. |
| Math and color | Scalar, vector and color arithmetic, comparisons, remap, range, channel extraction and assembly, `separate2/3/4`, color correction, HSV operations, numeric mixes and compositing. |
| Patterns | Checkers, ramps, splits, tiled shapes, grid, crosshatch, noise, fractal and cellular patterns. Procedural noise uses the MaterialX Jenkins lookup3 lattice. See the [SDK coverage report](materialx-coverage.md) for differences. |

See the [node signatures](../crates/renderer/src/materialx/nodes.rs) and [executable examples](../crates/renderer/src/materialx/tests.rs) for exact input and type combinations. Documents are limited to 4 MiB, 16,384 XML nodes, 16 nested definitions, 32 aliases per port, 1,024 expanded nodes and 512 numeric registers. Unsupported features include external includes and arbitrary shader code. Native jobs support static light graphs and [homogeneous media on closed convex meshes](volume.md). Scalar and vector MaterialX displacement move existing vertices and rebuild acceleration structures. Supply enough mesh resolution for the displacement frequencies. There is no MaterialX editor or persistent binding in the project format.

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

The integrator uses GGX visible-normal sampling, Smith masking, rough reflection and refraction, total internal reflection and Russian roulette. Explicit area-weighted mesh emitters and importance-sampled surroundings use multiple importance sampling with continuation paths. The coat is an approximation. Analytic light shadows use straight tinted attenuation through glass. The camera medium does not provide general volumetric path tracing. The command samples one instant per job and does not integrate shutter motion.

Linux hardware tests cover NVIDIA RTX 5090 Laptop and Intel integrated graphics. The [verification plan](plans/production-renderer/plan.md) tracks remaining graph conformance, workflow and performance work. Commercial renderer parity remains unverified.

## Repeating the device comparison

With Python and Pillow installed, run the following command on an idle machine with a hardware adapter.

```sh
python3 tests/agent/render_devices.py target/release/pentimento-render --runs 3
```

The script alternates CPU and GPU jobs using the studio project, ceramic graph, 384 × 224 pixels and 16 paths per pixel. It times each process from launch through PNG publication, so the median includes project loading, GPU initialization and encoding. It reports mean and maximum absolute differences in RGB display levels for the last pair. Override `--width`, `--height` and `--samples` for a larger shot. For a scene-linear comparison use the EXR hardware test in the verification plan.

For a check against exact results, build the release worker and run the standard-library Python benchmark. To select a second adapter, repeat the Python command with `WGPU_ADAPTER_NAME=Intel` or another matching name.

```sh
cargo build --locked --release -p pentimento-renderer --bin pentimento-render-agent
python3 tests/agent/render_diffuse.py target/release/pentimento-render-agent --runs 3
```

This benchmark checks linear RGBA pixels against the analytic response of a half-shadowed receiver and three diffuse bounces between parallel panels. The two scenes have only two triangles each. After the first image warms each device, the benchmark alternates requests and measures median elapsed time through the worker's statistics reply. The timing includes final readback and statistics, excludes scene loading and file encoding, and counts camera paths regardless of their length. These timings describe the two fixtures only. The [glossy studio](gpu-qualification.md) is a larger one.
