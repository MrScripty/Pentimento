# Production renderer goal

Pentimento gets a physically based production renderer that artists use from a page of its own, and that other programs, agents and game pipelines use without the editor. An artist opens **Render**, lights and looks at the scene in a converging path traced view, adjusts materials and light mixes, and sends stills, animations and baked lighting to a queue. The same renderer gives the same picture from Rust, C, Python and the agent.

[The plan](plan.md) holds the order of work, the current state and the evidence. [Issues](issues.md) holds known faults and limits.

## Finished means

Each line is a claim with its own evidence in the plan.

1. **Nothing lost.** Projects, painting, sculpting, animation, the browser and agents work as they do on `main`. Pictures traced from existing projects match `main` within sampling noise unless a change is intended and written down.
2. **A Render page.** Rendering, lighting and look development have a page beside Object, Paint, Sculpt and Edit mesh, with its own tools, options and dock. Described below.
3. **GPU rendering for real scenes.** Shading, sampling and traversal stay on the GPU for painted and MaterialX materials, textures, image based surroundings, mesh lights, glass, volumes and scenes of the size of the reef. A scene the GPU can't take is refused with the reason, and the artist chooses the CPU. No silent switch.
4. **Materials.** Layered surfaces, thin film, sheen, anisotropy, dispersion, subsurface scattering, transmission and free mixing of surface models, from Pentimento's own graphs and from MaterialX.
5. **Motion and effects.** Camera and deformation blur, hair and curves, uneven smoke and clouds with multiple scattering, displacement, instances, and noise removal that holds still across frames.
6. **Color and output.** ACEScg from input to file. Selectable monitor and film views, OpenColorIO configurations, passes, Cryptomatte, light groups and deep EXR.
7. **Two kinds of light map.** One EXR of the camera's view that can be relit without tracing, and lighting baked to the textures of objects for games. Described below.
8. **Dependable work.** Preview while rendering, pause, resume after a restart, cancel, memory limits with clear messages, a queue that survives a failed job, and repeatable results for a fixed seed.
9. **All frontends.** egui first. Then the Svelte interface (CEF and Electron) and Dioxus reach the same tools through the same messages. The browser build offers what WebAssembly can do and says what it can't.
10. **Proof.** Reference scenes for products, interiors, skin, glass, hair, volumes, many instances, HDR and animation. Measured against analytic results and Cycles at matched settings, with time, memory and error recorded for CPU and GPU.

## The Render page

The page follows the layout of Paint and Sculpt: tools in a strip at the left, options of the chosen tool along the top, a dock at the right and the view in the middle. Every control has a name, a hint and a keyboard path. The scene side owns all state. Panels show its last report and send commands.

* **View.** Path traced picture in the viewport that restarts when the scene changes and refines while it rests. Modeling view and traced view are one key apart. Region rendering, pause, samples and noise so far, device in use. Editing stays responsive while it traces.
* **Lighting.** Add, select, aim and place lights in the view, including area lights, surroundings and projected patterns. A light list with solo, mute, group and brightness. Place a light by where its highlight should fall.
* **Look development.** Material graph of the selected object beside the traced view, material previews, a neutral turntable setup, and saved looks to compare. Comparison of two pictures with a divider and a history of snapshots.
* **Camera.** Lens, focus by clicking, aperture, exposure, shutter, output size with a visible frame, saved cameras.
* **Light Mixer.** Sliders for brightness, color and temperature of each light and group on a captured picture, live, without tracing again. The mix can be written back to the scene's lights.
* **Passes and color.** Look through any pass. Choose the view transform and creative look.
* **Baking.** Choose objects, texture size, padding and kinds of light map. Check overlaps and texel density in the view. Bake and see the result on the object.
* **Queue.** Stills, animations and bakes in order, with progress, time left, pause and cancel. It keeps running while the artist works on other pages.

Settings travel with the project and join its undo history. Older projects open with defaults.

## Frame light map

One multilayer OpenEXR at camera resolution. It keeps unfiltered, scene-linear light by source and group, direct and indirect, by first scattering event and by receiver, with shadows, albedo, normals, position, depth, coverage and Cryptomatte. Neutral controls reproduce the original picture. Changes of brightness, color, group and balance match a fresh render with the same seed. Changes that need new paths (moved lights, geometry, visibility, roughness) are refused or flagged.

## Object light map

Light baked to the texture of each object or a shared atlas, with existing or generated coordinates. Charts, overlap repair, texel density, padding, seams and mip levels are checked. Irradiance stays apart from albedo. Lights and groups, direct and indirect, ambient occlusion, bent normals, directional maps, shadow masks and probes are available. Results are checked in Godot, Blender and Bevy.

## Outside this goal

These need programs or machines that aren't available here. They stay listed as unproven in the plan and in user documentation, and are never implied.

* Comparison with V-Ray, Arnold and RenderMan.
* Import checks in Unreal and Unity.
* GPU speed and picture quality on AMD hardware, on Windows and on a Mac. Builds and automatic checks still run for Windows and macOS.

## How the work runs

* `feat/production-renderer` is the parent branch. Each feature has a branch named `renderer/<feature>` and a pull request into the parent. It merges when its checks pass. The parent goes to `main` once the owner approves.
* One Rust build runs at a time and only on an idle computer.
* Five million faces is a performance target. It never becomes a limit.
* Noise removal is on by default. Research into better filters belongs to Tuldok.
