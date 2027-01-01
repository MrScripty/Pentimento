# Renderer foundation, December 2026

What was built and checked before the [current plan](../plan.md) began. Dated record. The plan and goal are the current authority.

**Status** In progress · **Phase** Headless and native project rendering · **Acceptance** partial

[Full production goal and light mapping requirements](../goal.md)

**Next slice** Integrate the light mixer and baking workflows into the editors, extend volume and light support, and qualify cross-renderer fidelity. See [integration risks and acceptance checks](../issues.md) and the [rendering guide](../../../renderer.md).

## Objective and decisions

Artists need reproducible CPU and GPU output from painted Pentimento projects with full MaterialX shading and production controls. Native still rendering comes first. Existing editor, agent, browser and sequence contracts keep their CPU default and existing projects remain readable. New wide-gamut assets require an updated reader. The integration owner starts and maintains this plan in the shared working tree. See [issues](../issues.md).

* The renderer crate owns transport and the scene crate owns project reconstruction and publication. Reconstruct the existing output world and bind per-render graphs by object ID. Missing targets, invalid data and unsupported operations must fail before output. Retain the existing PNG and linear EXR publication policy.
* Use the renderer crate's optional wgpu 30 compute support for batched closest hits. GPU mode traces camera, continuation and first analytic shadow intersections. CPU shading resolves further layers, mesh lights and surroundings. The opt-in GPU-resident paths below have separate, restricted shading contracts and reject unsupported inputs. No silent CPU substitution. Hardware acceptance requires actual dispatch and picture comparison.
* Parse XML with roxmltree 0.21.1 (MIT or Apache-2.0, existing registry lock, immutable nodes for resolving links). Use SDK 1.39.4 for independent validation only. Use a bounded graph compiler for the supported surface vocabulary and explicit texture inputs. Maintain it against the MaterialX definitions and test unsupported cases. Single-output local definitions are included. Broader coverage requires additional conformance work.
* Scope initial runtime evidence to native Linux x86_64 using Rust 1.99.1 with the agent features. No release or speed claim. Reopen if device limits, representation loss, resource use or authoring requirements invalidate these decisions.

## Composition review (applicable)

A prepared scene owns geometry and lighting. Each job supplies a camera, sampling and output settings. Material bindings belong to objects even where underlying materials are shared. The integrator owns ordered path state and random streams per pixel and sample. Device batches can change in size without changing sample identity. No global renderer state or project migration. Callers supply project, destination and explicit overrides. They never handle GPU buffers, graph registers or PDFs. GPU layout, device failure and readback evolve together behind the intersection interface. XML traversal and node evaluation change together behind a compiled surface, while BRDF changes affect shared transport. Removing any of these modules would move device lifetimes, graph validation or probability accounting into the render loop. Each is independently testable. Only adding surface properties requires coordinated graph, hit and transport changes. The cost of hybrid sharing is synchronization on each bounce. Validate quality and throughput separately.

## Milestones and ownership

1. **Delivered** Native CPU and hybrid project stills, GGX, graph bindings, clip sampling, adaptive sampling, filtering and compositing passes. T, M, G and P cover the first milestone.
2. **Headless rendering** Extract the integrator and device support into a reusable crate, support in-memory and agent jobs, add ACEScg transport and color-managed output. See R, S, C and A below.
3. **Planned** Complete graph and device coverage. Extend fixtures against independent MaterialX render and validation cases for X. Reassess SDK integration and device-resident evaluation before extending the compiler.
4. **Planned** Production workflow qualification. Extend renderer, project controls, UI and test scenes after identifying representative quality and resource targets for Q.

## Acceptance

All claims use automated evidence except Q, which combines measurements and visual review. Run hardware cases explicitly. The reproducible commands below use the local Rust toolchain and the CI build with the scene crate at optimization level zero.

|ID|Criterion and oracle|Kind / environment|Status|
|---|---|---|---|
|T|Matched BSDF evaluation and sampling, finite energy, deterministic slicing|focused / independent of platform|passed|
|M|Graph links, values, and failures observed at the surface|contract / independent of platform|passed|
|G|Actual hardware computes closest hits and renders a multi-bounce scene consistent with CPU|integration / required real GPU|passed|
|P|Saved project through native command to decoded PNG and EXR, material changes observable, no overwrite on failure|user workflow / representative|passed|
|I|Keep the editor, browser, project and agent behavior delivered on main, including denoising and material transport|integration / native and browser|partial|
|F|Camera-resolution multilayer light map, Cryptomatte and relighting matching fresh renders|integration / native, editor and agent|partial|
|U|Per-object and shared UV lighting bakes matching irradiance references and game engines|integration / external consumers|partial|
|X|Full graph semantics against independent MaterialX corpus across devices|contract / required real|pending|
|Q|Production quality, workflow coverage and performance compared on representative scenes against reference renderers|user workflow / required real|pending|

## Verification record

Linux x86_64, 2026-12-30. All paths below are relative to the repository root.

Before extraction the stable run passed 589 scene tests and five command tests. It skipped 72 library cases and one hardware workflow by default. The renderer's two GPU library cases and the hardware workflow were run separately on both adapters. The painting library passed 342 tests with one benchmark ignored. The earlier concurrent runs hit a sky setup timeout and a missing executable while a project recovery test relaunched itself during a rebuild. Both passed in the stable run with unchanged assertions. Formatting and diff checks passed. Clippy completed with existing warnings outside the new renderer modules.

* T — [Transport tests](../../../../crates/renderer/src/bsdf/tests.rs) cover GGX integration, reciprocity, total internal reflection and limiting cases. Mesh and sky sampling tests compare against independent integrals. Additional regressions cover cancellation, flat-field noise, sharp boundaries, translated geometry and deterministic slicing.
* M — [Graph tests](../../../../crates/renderer/src/materialx/tests.rs) exercise linked parameters, multiple outputs, local definitions, texture addressing, transforms, malformed data and resource limits. The optional [SDK check](../../../../tests/agent/materialx_graphs.py) validates documents using MaterialX 1.39.4 and compares a rendered mix with a known literal and a numbered UDIM binding with a single-image binding. Both comparisons produced identical PNG bytes. Install the Python bindings separately to run it.
* G — [Compute tests](../../../../crates/renderer/src/gpu/tests.rs) passed on NVIDIA GeForce RTX 5090 Laptop GPU and Intel Graphics ARL. The [hardware job](../../../../crates/scene/tests/renderer.rs) traced 6,144 camera paths on each device in each working space, Rec.709 and ACEScg. Relative absolute error summed over each tested channel and normalized by CPU energy was below 1% for alpha, distance, red albedo, RGB beauty and green indirect light. The NVIDIA studio PNG used 22,020,096 camera paths.
* A separate [studio comparison](../../../../tests/agent/render_devices.py) used 384 × 224 pixels and four samples per pixel on CPU and the NVIDIA adapter. The mean absolute difference was 0.0012 on a 0–255 display scale, with a maximum of 94 on one or more channels. CPU uses double-precision ray-triangle arithmetic while WGSL uses single precision. Small differences can select different paths. The low mean does not promise pixel equality. This CI run overlapped other tests, so its timings cannot establish a speedup.
* P — [Saved-project tests](../../../../crates/scene/tests/renderer.rs) exercise the actual command and decoded outputs, protected publication, cancellation, unavailable adapters, animation, adaptive sampling and preservation of all raw channels during denoising. The existing agent rendering and restart workflows passed. The browser crate passed a wasm32 compile check.

```sh
scene_test() {
  cargo +1.99.1 test --locked --profile ci --config 'profile.ci.package.pentimento-scene.opt-level=0' \
    -p pentimento-scene --features agent "$@"
}
cargo +1.99.1 test --locked --profile ci -p pentimento-renderer --no-default-features
cargo +1.99.1 test --locked --profile ci -p pentimento-renderer
cargo +1.99.1 run --locked --profile ci -p pentimento-renderer --no-default-features --example headless
scene_test --lib --test renderer -- --test-threads=8
cargo +1.99.1 test --locked --profile ci -p pentimento-renderer -- --ignored --nocapture
scene_test --test renderer -- --ignored --nocapture
WGPU_ADAPTER_NAME=Intel cargo +1.99.1 test --locked --profile ci -p pentimento-renderer -- --ignored --nocapture
WGPU_ADAPTER_NAME=Intel scene_test --test renderer -- --ignored --nocapture
cargo +1.99.1 test --locked --profile ci -p painting --lib
cargo +1.99.1 check --locked --profile ci -p pentimento-scene --lib --features atmosphere
cargo +1.99.1 check --locked --profile ci --target wasm32-unknown-unknown -p pentimento-wasm
python3 examples/rendering/agent.py target/ci/pentimento-render-agent
python3 examples/rendering/agent.py target/ci/pentimento-render examples/rendering/studio.pentimento --serve --working-space acescg
python3 tests/agent/rendering.py target/ci/pentimento-agent
python3 tests/agent/workflow.py target/ci/pentimento-agent
python3 tests/agent/materialx_graphs.py target/ci/pentimento-render
python3 tests/agent/render_devices.py target/ci/pentimento-render --runs 1 --samples 4
```

## Outstanding work

See [issues](../issues.md) for integration, color, agent limits, MaterialX and production qualification. Hardware agreement on this scene does not qualify other scenes, devices or renderers.

## Headless renderer and color science

**Status** Implemented. The renderer crate owns path tracing and has no editor or scene dependency. The scene crate converts authored assets and implements the lighting interface. This keeps the browser and editor on one integrator while allowing batch tools to prepare a scene once. The standalone Rust interface accepts owned data and returns in-memory frames. A local, versioned JSON Lines worker exposes reusable scene state. The existing project command keeps its positional interface.

|Owner|Exclusive responsibility|Acceptance|
|---|---|---|
|Integration|Manifests, lock, renderer core, film, device integration, project adapter, CLI, documentation and integration tests|R. Standalone dependency tree, repeated in-memory jobs, CPU/GPU and project output agreement, browser check|
|CPU|Renderer input types, lighting interface, texture and surface sampling, scene conversion|S. Validated meshes and indices, comparable built-in lighting, invalid data rejected before tracing|
|MaterialX|Color math, Crispen attribution and MaterialX input transforms|C. Independent RGB reference values, D60 adaptation, correct EXR pixel values and metadata, linear passes and unchanged data channels|
|GPU|Local agent worker, framing, validation, lifecycle and CLI tests|A. Correlated repeated renders with bounded input, no stale state after errors, no overwrites|

The [agent protocol](../../../render-agent.md) uses local pipes to a trusted caller. It keeps the prepared scene and its last valid MaterialX bindings after a rejected update. The [renderer](../../../../crates/renderer/README.md) can also be used from Rust with no project loader. [Crispen attribution](../../../../THIRD_PARTY_NOTICES.md) records the source of the gamut conversions. The renderer has no runtime dependency on Crispen.

### Verification after extraction

* R — The [Rust example](../../../../crates/renderer/examples/headless.rs) also ran from a separate Cargo project with the CPU-only path dependency and an independent lockfile. Each shot traced 49,152 paths. The two views covered 19.8% and 14.3% of the image. The dependency trees exclude Bevy, the scene crate, project IPC and windowing. Disabling default features also removes wgpu. The [device reuse test](../../../../crates/renderer/tests/headless.rs) passed on both hardware adapters after changing a MaterialX binding between GPU and CPU jobs.
* S — [Validation and light sampling](../../../../crates/renderer/src/input.rs), [surface sampling](../../../../crates/renderer/src/surface.rs) and [project conversion](../../../../crates/scene/src/export/tracer/input.rs) tests cover invalid geometry, transforms, texture indices, painted reflection strength, data maps, mirrored glass and legacy material limits. The scene adapter clips legacy out-of-range values before modulation, so textured values outside the normal interval can differ from earlier versions.
* C — [Linear film tests](../../../../crates/renderer/tests/headless.rs) verify AP1 and AP0 values and chromaticities, light transport under colored illumination, and invariant sampling and filtering across output gamuts. The variance check uses a known two-color distribution. Project tests cover PNG exposure, EXR invariance to display settings and [panorama import](../../../../crates/scene/src/look/environment.rs).
* A — [Worker tests](../../../../crates/renderer/tests/agent.rs) cover repeated requests, failed scene and material replacements, image retention and release, bounded input and numeric summaries. The [Python example](../../../../examples/rendering/agent.py) worked with both standalone and saved-project workers. The original project agent passed rendering, restart and published-contract checks.

The CPU-only renderer passed 54 tests. The default build passed 55 with three hardware cases run separately. All seven ordinary project render tests passed and the eighth passed on both adapters. The renderer passed Clippy with warnings denied. The browser compile check passed. The standalone atmosphere feature check passed with unrelated unused code warnings.

The optimized `pentimento-render-agent` binary ran the Python client and a GPU → CPU → GPU session on the NVIDIA adapter. All three requests traced 12,288 paths in ACEScg on one prepared triangle. The reported means and peaks matched exactly for this case. The hardware project comparison initially used a test helper that required Rec.709 tags on every EXR. The corrected helper checks the full expected chromaticities for each color space. Both devices passed the comparison in both spaces.

After extraction the scene suite passed 557 tests in a single run. Three additional checks covered legacy material handling and EXR panorama loading. The final run was interrupted after 558 passes and 70 skips while the release build ran. Comparing the log against the executable's test list identified two unfinished tests, `reflections_are_means_over_everything_around` and `many_objects_stay_independent_and_editable_after_restart`. Both passed on a separate run of the same executable, accounting for all 560 enabled tests.

## Project color management

**Status** Implemented for the [documented inputs and outputs](../../../color-management.md). Use a common color library with scene-linear ACEScg for incoming color and float processing. Preserve signed values through scene reconstruction and trace capture, subject to half-float editor texture precision. Existing display, browser and model interchange formats still need explicit conversions at their respective edges. Preserve the legacy interpretation of existing data. Data maps, masks and alpha bypass color transforms.

The integration owner controls the plan, shared interfaces, manifests and lockfile, import, texture documents, tracer, project defaults and integration checks. Color math and input profile recognition belong to the color library owner. The lighting owner handles panorama and slide storage, validation and sampling. The painting owner handles compositing and UV editing of signed float textures. These changes are disjoint and the integration owner verifies the assembled result. Prove input conversion with numeric primaries, high precision with signed or HDR samples before and after persistence, data separation with a shared image, and end-to-end behavior with actual rendered output. Run renderer, project, painting and browser build checks. Check compatibility with existing project, agent and material workflows.

### Color verification

* [Input tests](../../../../crates/color/src/input_tests.rs) cover embedded RGB ICC, PNG cICP and gamma, custom EXR primaries, source overrides, transfer curves, signed values and alpha. The shared library passed 13 tests. [MaterialX tests](../../../../crates/renderer/src/materialx/tests.rs) check literals and texture nodes, source profiles, explicit overrides and unassociated EXR color alongside raw numeric samples.
* [Saved-project tests](../../../../crates/scene/tests/renderer.rs) import the same Display P3 file as color and data, check out-of-gamut coordinates and compare the rendered albedo to the expected AP1 ratios. A second case saves an EXR texture, discards the source, paints and checks a 32-bit linear EXR. The [canvas test](../../../../tests/agent/canvas.py) reimports an AP0 export and samples it in AP1. The [layer test](../../../../tests/agent/layers.py) compares the data PNGs byte for byte across both export modes.
* The standalone CPU-only suite passed 55 tests. The default build passed 56, with three additional hardware tests on each of NVIDIA RTX 5090 Laptop and Intel Graphics (ARL). All nine ordinary project rendering tests passed. The project CPU and hybrid comparison passed in both working spaces on both adapters. The editor separately passed hardware tests for HDR surroundings, EXR projector radiance and slide atlas transitions.
* The browser and native atmosphere checks passed. The latter has unused-code warnings. Both color and renderer crates passed Clippy with warnings denied. The optimized worker ran the Python example. A separate Cargo project rebuilt the CPU-only path dependency and rendered both views with 49,152 paths each. Schema validation, agent workflows, surface painting, embedded lighting and the MaterialX 1.39.4 validation and render comparisons passed.
* The full scene run passed 578 tests, skipped 70 and found one outdated assertion that required negative RGB rejection. Only the test changed after this run. It now checks full and incremental validation for signed finite RGB, negative alpha and nonfinite RGB. The corrected test and 15 related tests passed together, covering all 579 enabled scene tests across the runs.

## Integrated lighting and baking

After integrating `fe84dad`, the native project tests passed on CPU and the hardware comparison passed in both working spaces on NVIDIA RTX 5090 Laptop and Intel Graphics ARL. The browser target compiled. Material, rendering, workflow, layer, canvas, lighting, surface painting, schema and MaterialX agent checks passed. The full scene suite encountered an existing PID-based temporary directory collision. The affected case passed independently. Run with a fresh `TMPDIR` when sandbox processes reuse PIDs.

* F — [Frame tests](../../../../crates/renderer/tests/lightmap.rs) compare a two-bounce scene with an independent render at twice the lamp power. They verify source reconstruction, camera data, sampled transparency, separate adjustments across overlapping receivers and decoded Cryptomatte planes. The GPU comparison passed on both adapters. The [full HD example](../../../../examples/rendering/relight.py) traced 2,073,600 ACEScg paths on CPU and extinguished one of two equal panels. The mean red ratio was 0.50000 and the decoded header contained both mesh IDs in a 1920 × 1080 EXR. This simple fixture does not measure production throughput.
* U — The [bake tests](../../../../crates/renderer/src/bake.rs) exercise diffuse irradiance, UV layout, dilation, invalid input, time, cancellation and camera isolation. See [runtime usage](../../../baking.md). External game engine verification, automatic unwrapping, atlases, separate light layers and GPU baking remain open.

## Follow-up implementation

Continue on the open renderer branch. Preserve CPU-only builds, browser compatibility and the existing headless protocol. Work in parallel on disjoint source files. The integration owner maintains public API and worker compatibility, the surface adapters, color processing, tests and acceptance record.

| Work | Owner | Acceptance |
|---|---|---|
| X2 | Graph compiler | Typed standard nodes and SDK-generated positive and negative probes. Track per-definition coverage separately from numeric equivalence. |
| X3 | Integration | Lower supported OpenPBR 1.1, glTF PBR 2.0.1 and USD Preview Surface 2.6 ports to shared shading. Check defaults, linked values, masks, emission, normals, version failures and unsupported non-neutral lobes. |
| G2 | Device | Native guided denoising on actual GPU compute, with guide, signed HDR, transparency, cancellation and raw-pass parity checks. |
| U2 | Texture baking | Generate or repair UVs and bake multiple meshes into a shared atlas. Verify overlap, scale, padding, identity and energy against per-object bakes. |
| A2 | Integration | Expose layout and atlas baking to worker clients with bounded transfer, invalidation on scene changes and no duplicated geometry upload. |
| F2 | Integration | Extend frame mixing with named groups and color controls and test exact reconstruction, invalid inputs and independent per-receiver adjustments. |
| C2 | Integration | Allow caller-selected display transforms on the headless path. Preserve original linear pixels and data channels. Compare against independent OCIO results. |

The SDK is used for conformance tests. No runtime plugin loading or automatic includes are added. Test CPU, feature-disabled and Linux hardware paths independently. Track remaining shader, transport, device, frontend and cross-platform coverage separately from these milestones.

| ID | Owner | Additional acceptance |
|---|---|---|
| G3 | Device | Opt-in resident Lambertian transport, hardware dispatch and timing with documented constraints. Reject incompatible jobs. |
| F3 | Integration | Retain the camera scattering event per source and receiver. Check linear lobe gains, neutral reconstruction, PNG views and EXR layers. |
| F4 | Integration | Reopen an editable single-file EXR with no geometry or device. Validate neutral and altered frames, overlap, metadata and invalid data. |
| U3 | Texture baking | Directional lighting, AO, bent normals and per-source or grouped direct and indirect outputs. Verify energy, gutters and independent runtime consumption. |
| A3 | Integration | Preserve CPU sampling state across calls. Resume checkpoints across thread counts and compare both filtered and raw results. Retire worker handles on mutation. |

### Follow-up results on Linux x86-64

The headless APIs and native worker have the following evidence. These checks cover selected scenes. Full production acceptance in [the goal](../goal.md) remains open.

* **F2–F4**. [Light map tests](../../../../crates/renderer/tests/lightmap.rs) exercise source groups, Kelvin controls, first-event decomposition and receiver-specific relighting at transparent edges. The [restart example](../../../../examples/rendering/archive.py) saved one 59,892,888-byte ACEScg EXR with 2,073,600 samples and Cryptomatte. A new process with no scene reproduced the neutral and edited mean RGBA. Switching off one of two symmetrical panels gave a red ratio of 0.50000000018. This fixture used a single camera sample per pixel.
* **U2–U3**. [Bake tests](../../../../crates/renderer/src/bake) cover chart generation and repair, atlas packing, lighting decomposition, gutters, directional response, finite-distance ambient visibility and bent normals. The [Bevy consumer](../../../../crates/scene/tests/baked_game.rs) sampled secondary UVs and a half-float lighting texture on two panels. The 128 × 64 GPU frame had linear RGB RMS error 0.000808 against analytic irradiance. The other game engines, GPU baking and compressed runtime textures remain unqualified.
* **C2**. [Python worker checks](../../../../tests/agent/render_client.py) used PyOpenColorIO 2.6, ACES 2.0 SDR and seven patches in each of three output spaces. Maximum absolute float error was 0.00000191. The 65³ preview matched the reference 8-bit codes on these samples. Test gamut boundaries, HDR displays and other processors before making broader accuracy claims.
* **G2–G3**. Twenty opt-in renderer tests passed on each of the NVIDIA GeForce RTX 5090 Laptop GPU and Intel Graphics ARL. These cover hardware traversal, GPU denoising, resident Lambertian and GGX sampling, textures, displacement refresh and relighting. [Device selection and limits](../../../renderer.md) apply. General MaterialX graphs run on the host.
* **X2–X3**. [MaterialX SDK results](../../../materialx-coverage.md) include resource selection, multi-output definitions, scalar and vector vertex displacement and supported surface terminals. Acceptance in an SDK fixture does not establish numerical equivalence.
* **A2–A3**. Worker commands page chart UVs and reuse prepared geometry. [Progressive tests](../../../../crates/renderer/tests/progressive.rs) compare interrupted and uninterrupted CPU renders, including both denoisers, adaptive sampling and exact final EXR bytes. Persistent checkpoints require a trusted caller to supply a stable scene key.

Ordinary `render` and progressive `finish` now also support `exr_chunks` for extra passes. The optimized worker produced an 8,495,909-byte multichannel EXR for the one-sample, denoised 1920 × 1080 test in [render_client.py](../../../../tests/agent/render_client.py) with `--hd`. Compression varies by image. The worker retains the complete file during download.

### Transport and large scenes

| Slice | Scope | Evidence and limits |
| --- | --- | --- |
| G4 | Resident glass | [GPU tests](../../../../crates/renderer/src/gpu/resident/tests/glass.rs) cover nested indices, Fresnel events, tint, refraction and internal reflection. [CPU and hybrid tests](../../../../crates/renderer/tests/glass.rs) cover relative indices and invalid crossing order. |
| T2 | Spot, rectangle and disk lights | [Area light tests](../../../../crates/renderer/tests/area_lights.rs) exercise sampling and visibility in the general renderer. |
| T3 | [Bounded media](../../../volume.md) | Homogeneous absorption, emission and single scattering on the CPU and hybrid paths. Relighting stores a fourth scattering category. |
| X4 | MaterialX lights and volumes | [SDK sweep](../../../materialx-coverage.md) accepts at least one form of all 689 standard library definitions. Three transforms pass only in compact form. The Disney and generic surface probes also pass with the subset below. Numerical conformance remains open. |
| A4 | [Packed input](../../../render-agent.md#uploading-geometry-and-textures) | Native and Python tests cover signed color, multiple chunks, failed loads, retries and handle retirement. |

With Rust 1.99.1, the renderer passed 167 default and 161 CPU-only tests, including doctests. The 30 additional hardware tests passed separately on Intel and NVIDIA. Both builds passed Clippy with warnings denied. The Python OCIO check measured a maximum absolute channel error of 0.00000191 and identical 8-bit preview values for the tested patches.

### Glass, closures and interactive relighting

* **T4 and X5**. CPU and hybrid paths now track enclosing dielectric boundaries. [MaterialX coverage](../../../materialx-coverage.md) includes selected Disney Principled and generic surface graphs with independent diffuse lobes. All 14 additional definitions and two connected numerical probes passed alongside the 689 standard library definitions. Restrictions include anisotropy, arbitrary closure networks and nonzero Disney transmission.
* **G5**. [GPU lamp tests](../../../../crates/renderer/src/gpu/resident/tests/lights.rs) cover spot attenuation, projected solid angle, shadows and glossy reflection. The documented disk fixture produced mean RGB (0.100011, 0.050005, 0.150016) on NVIDIA against (0.1, 0.05, 0.15) analytically.
* **F5**. The [standalone Light Mixer](../../../render-agent.md#interactive-light-mixer) edits a retained frame using receiver IDs and Cryptomatte labels. The [interactive test](../../../../tests/agent/mixer.py) under Xvfb exercises object isolation, rapid changes, exposure, comparison, reset, clipboard JSON, export, reopening and refusal to replace existing files. Integration in Pentimento's built-in editors remains open.
* **F4 regression**. The v2 worker read the original v1 frame and a new 60,026,383-byte v2 archive. Both 1920 × 1080 cases returned a red ratio of 0.50000000018 with one panel dark. The v2 example including capture and restart took 30.01 seconds and peaked at 1,984,892 KiB RSS while other builds ran. This measures one test machine under load.

### Native embedding and independent comparisons

* **A5**. The [C11 shared library](../../../../bindings/c/README.md) provides thread-affine in-process sessions and borrows linear or encoded bytes. Native tests and the Linux x86-64 C consumer passed with default features and with GPU dependencies disabled. GCC instrumented the host with AddressSanitizer and UndefinedBehaviorSanitizer. Rust owns the buffers.
* **T5**. The optional rotated Halton sampler reduces raw relative L1 from 2.57% to 0.99% against the rectangular emitter integral at 256 samples. At four samples RMSE increased slightly. [Reproduce the Cycles and Open Image Denoise comparison](../../../renderer-reference.md). Adaptive and resident jobs require independent sampling.
* **Q**. In the [glossy studio test](../../../resident-qualification.md) at 512 × 288 and eight samples, median warm times were 1.579 s CPU, 0.047 s NVIDIA resident and 0.189 s Intel resident. Both hybrid paths were slower than CPU. This measurement predates the new optional sampler and includes contention with other builds.

The combined renderer passed 184 default tests, 177 CPU-only tests and 37 hardware checks on each of NVIDIA and Intel. The hardware checks include a CPU versus hybrid Halton comparison. Clippy passed both renderer configurations with warnings denied.
