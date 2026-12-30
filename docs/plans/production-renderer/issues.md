# Renderer issues

## I · Integration with main · qualification

The tested proposal started at `69b6b21`. The comparison target `fe84dad` includes changes to the same tracer after that point. The standalone integrator now includes the upstream surface, camera, lighting and incremental denoising changes. The focused scene tests and agent workflows pass. Continue qualifying browser, device and editor behavior against both sets of expectations.

* Verify the port from `756834e` for skin, leaf transmission, camera-visible canvases, extended lights, haze and glow. Keep the rest-pose export and posed pattern corrections. Compare both CPU and hybrid outputs for each new sampling path.
* The compensated lobe restores energy lost by single scattering. The [single-scattering test](../../../crates/renderer/src/bsdf/tests.rs) expects about 31% return from a fully rough white metal at normal incidence. The complete surface test on main requires at least 97.5%. Verify the complete model under uniform illumination, including mixed lobes. In [lit surface sampling](../../../crates/renderer/src/surface.rs), check that HDR texture values above one cannot amplify reflected light. Preserve signed HDR emission.
* Preserve the default-on `denoise` setting, saved project and agent compatibility, and incremental editor and browser filtering from `e3d7350`. The proposal's [native output filter](../../../crates/renderer/src/shot/native/denoise.rs) is optional. Test saved files with and without the setting, noise reduction and stability of deterministic lighting, signed colors, transparency, untouched raw passes and cancellation.

## A · Worker limits for large jobs

The [worker](../../../crates/renderer/src/agent.rs) caps requests at 16 MiB and EXRs with passes at 1,048,576 pixels. A 1920 × 1080 ordinary render with passes exceeds this limit. The separate lightmap command permits 2,097,152 pixels and passed the two-panel 1080p check. The worker handles requests synchronously. Use the in-process Rust API for larger jobs or cancellation. The worker can deliver camera light maps and UV bakes in 1 MiB reads from an encoded EXR up to 1 GiB. It still needs the entire file in memory. Qualify streaming encoding and interruptible jobs before full-resolution batch production.

## X · MaterialX conformance · high

The graph owner needs to compare evaluated values and rendered pictures with an independent MaterialX implementation. SDK 1.39.4 validates the included sample and positive fixtures. Library validation checks graph structure and node resolution only. Pentimento has its own evaluator, noise basis and surface model. Local graph definitions currently have a single output. Closure mixing, additional surface models and lobes, arbitrary implementations, external includes, full color management, volumes and displacement remain open. Establish a reference corpus and decide on runtime SDK integration before claiming full interoperability.

## Q · Production qualification · high

The renderer owner needs matched reference scenes, independent reference builds and quality, throughput and memory targets. The small hardware tests measure agreement on selected channels. The included [studio still](../../images/ceramic.png) exercises the workflow. Neither establishes parity with V-Ray, Arnold, Cycles or RenderMan.

* Measure startup, memory and frame time for CPU and hybrid rendering on light-heavy and geometry-heavy shots. GPU readback occurs on every wave and shadowed analytic light. Mesh and environment visibility still run on CPU. A scene has to fit the adapter buffers.
* Qualify temporal stability, low-probability lighting, mapped normals, thin geometry, glass, volumes and color across devices. Adaptive sampling can miss rare events. Direct shadows through glass approximate attenuation along a straight segment.
* Integrate device selection and graph authoring with the editors and project format. Native overrides currently last for a single render or a worker session. Shutter integration, hair, general volumetric transport and production asset management remain open.

## C · Color workflow limits

[Input management](../../color-management.md) now covers embedded RGB profiles, named source spaces and linear EXR exchange. The live display still targets sRGB, and the editor has no custom monitor or OCIO view selection. Paint authoring and older layer modes retain their linear Rec.709 bounds. Wide textures use signed half floats in the editor, subject to rounding. Qualify precision with representative HDR assets and add selectable display transforms and explicit source assignment in the editor before claiming a complete studio color pipeline.
