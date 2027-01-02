# Renderer issues

## I · Integration with main · qualification

The parent contains `main` up to the 0.1.0 release. The published reef, traced at 480 × 270 with 48 samples, was compared with 0.1.0 on 31 December 2026. Green and blue agree within 0.3%, where two seeds of 0.1.0 differ by 0.05%. Blocks of 30 pixels differ by 2% (two seeds: 1%). Three differences are intended:

* Transport in ACEScg makes light that bounces between strongly colored surfaces redder. The reef gains 5% linear red. In Rec.709 transport the red of the old version returns.
* The surface model is balanced in both directions, where 0.1.0 balanced only the viewer's. Polished plastic, metal and coats are 1–2% brighter.
* Glass that overlaps glass is resolved as nested solids and is up to 8% darker. A single body is unchanged.

The comparison found skin 56% too bright under surroundings and glowing meshes, and velvet up to 20% too dark. Both are fixed and [covered](../../../crates/renderer/tests/skin.rs).

* Verify the port from `756834e` for skin, leaf transmission, camera-visible canvases, extended lights, haze and glow. Keep the rest-pose export and posed pattern corrections. Compare the processor and the card for each new sampling path.
* The compensated lobe restores energy lost by single scattering. The [single-scattering test](../../../crates/renderer/src/bsdf/tests.rs) expects about 31% return from a fully rough white metal at normal incidence. The complete surface test on main requires at least 97.5%. Verify the complete model under uniform illumination, including mixed lobes. In [lit surface sampling](../../../crates/renderer/src/surface.rs), check that HDR texture values above one cannot amplify reflected light. Preserve signed HDR emission.
* Preserve the default-on `denoise` setting, saved project and agent compatibility, and incremental editor and browser filtering from `e3d7350`. The proposal's [native output filter](../../../crates/renderer/src/shot/native/denoise.rs) is optional. Test saved files with and without the setting, noise reduction and stability of deterministic lighting, signed colors, transparency, untouched raw passes and cancellation.

## R · Render page

* Baking shows neither overlaps nor texel density in the view, and not the result on the object.
* The queue doesn't survive a restart of the editor.
* The editor keeps drawing the scene behind the traced picture, which takes up to half of the card.

## G · GPU path

* Paint that changes the finish of an object, and another picture or shape, copy the whole scene again. That takes many seconds on the reef. Other values of a material don't.
* Exact light below surfaces makes the reef trace a fifth slower. Directions that favor the way out (Dwivedi sampling) would need fewer turns.
* The noise reduction leaves fog and smoke before surfaces as it is.
* Passes and light groups of an animation are cleaned frame by frame.
* The first picture with smoke takes about 20 seconds, because its shader is compiled then.
* Switching a part of a graph on for the first time compiles a shader, which takes about 10 seconds. Another number doesn't.
* Early stopping makes pictures up to 0.9% darker than all samples would.
* The work on materials (#44) made scenes without graphs about a tenth slower, from 2.78 to 2.5 million paths a second on the reef. Find out which of its changes did that.

## A · Worker limits for large jobs

The [worker](../../../crates/renderer/src/agent.rs) caps requests at 16 MiB. Use `exr_chunks` for multichannel stills above the 1,048,576 pixel inline pass limit. Ordinary renders and bakes permit up to 8,388,608 pixels and camera light maps permit 2,097,152 pixels. A 1920 × 1080 editable map passed an independent process restart. Chunked exports are read in blocks of up to 1 MiB, but the full encoded file still occupies worker memory. CPU sweeps support cancellation between commands. GPU, bake and light map requests remain synchronous. Packed input uploads support 512 MiB of staged geometry and textures. Qualify streaming encoding, interruption and recovery before full-resolution batch production.

## X · MaterialX conformance · high

The [SDK sweep](../../materialx-coverage.md) exercises all 689 standard library definitions with at least one accepted form. Three transforms require explicit spaces. The Disney Principled and generic surface probes pass. Disney transmission, sheen, anisotropy and subsurface remain unsupported. So do scattering and absorption inside glass of the surface models, thin walls, brushed coats and the free colors of Schlick reflection. Numerical conformance to independent shader implementations remains largely untested. Static displacement requires a tessellated input mesh. Arbitrary implementations, external dependencies, scene-level color management and heterogeneous media remain open.

## Q · Production qualification · high

The [Cycles and OIDN comparison](../../renderer-reference.md) covers one smooth shadow. The [glossy studio qualification](../../gpu-qualification.md) covers both devices on a small two-bounce scene. Remaining work includes broader reference scenes, independent reference builds and quality, throughput and memory targets. The small hardware tests measure agreement on selected channels. The included [studio still](../../images/ceramic.png) exercises the workflow. Neither establishes parity with V-Ray, Arnold, Cycles or RenderMan.

* Measure startup, memory and frame time on light-heavy and geometry-heavy shots. A scene has to fit into the memory of the card.
* Qualify temporal stability, low-probability lighting, mapped normals, thin geometry, glass, volumes and color across devices. Adaptive sampling can miss rare events. Direct shadows through glass approximate attenuation along a straight segment.
* Integrate device selection and graph authoring with the editors and project format. Native overrides currently last for a single render or a worker session. Shutter integration, hair, general volumetric transport and production asset management remain open.

## C · Color workflow limits

[Input management](../../color-management.md) now covers embedded RGB profiles, named source spaces and linear EXR exchange. The Python client can process linear output with a host OCIO config. The live editor display still targets sRGB, and the editor has no custom monitor or OCIO view selection. Paint authoring and older layer modes retain their linear Rec.709 bounds. Wide textures use signed half floats in the editor, subject to rounding. Qualify precision with representative HDR assets and add selectable display transforms and explicit source assignment in the editor before claiming a complete studio color pipeline.
