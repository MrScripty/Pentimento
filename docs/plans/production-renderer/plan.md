# Production renderer plan

**Status** Active · **Acceptance** partial · **Current phase** M5 Motion and effects

**Next slice** Smoke and clouds in the shape of an object (`renderer/volumes`), then shared geometry, light below surfaces by random walks, hair and steady filtering.

[Goal](goal.md) · [Issues](issues.md) · [Record of the foundation](reports/foundation.md) · [Record of the GPU path](reports/gpu-path.md) · [Record of the materials](reports/materials.md) · [Record of motion and effects](reports/motion.md) · [Renderer guide](../../renderer.md)

## Decisions

* `crates/renderer` owns light transport and has no editor dependency. `crates/scene` turns projects into renderer scenes and owns the state of the Render page. Frontends show that state and send commands from `crates/ipc`.
* Every editor, the browser and the agent trace with one integrator. The processor is the reference for the card.
* The card reports a scene it can't take. Nothing falls back without telling.
* Rendering is an edit mode of its own, like Paint and Sculpt. What decides about pictures is part of the project. Device, samples and region of the traced view belong to the open editor.
* Interactive rendering works on a snapshot of the scene outside the frame loop, so editing never waits for it.
* Cycles from Blender 5.0 is the independent reference. Unavailable references stay listed as unproven.
* One integration owner. Sub-branches start from the parent and merge into it with a pull request. Work with disjoint files may run in parallel. Builds run one at a time.

## Milestones

| | Outcome | Accepted when | State |
| --- | --- | --- | --- |
| M1 | Stable base | All checks pass on the parent. The reef and the example projects match `main` within noise. | Done |
| M2a | Render page in egui: traced view, device, quality, regions | An artist can enter Render, watch the picture converge, edit a light and see it restart, all through the real window. | Done |
| M2b | Lighting and look development tools | Lights, solo, groups, highlight placement, materials, comparison and snapshots work in the window and undo. | Done |
| M2c | Passes, Light Mixer, baking and queue | Look at a pass. Mix without tracing and write back. Bake to objects. Run a queue while painting. | Done. [Open points](issues.md#r--render-page) |
| M3 | Complete GPU path | Everything an editor can build is traced on the card and matches the CPU within noise. The reef renders. Time and memory recorded. | [Done](reports/gpu-path.md) |
| M4 | Materials | Each new lobe conserves energy, matches its analytic case and agrees between CPU and GPU. MaterialX graphs and fog run on the card, and the hybrid and resident paths go. | [Done](reports/materials.md) |
| M5 | Motion and effects | Blur, hair, uneven volumes and steady filtering match references on fixtures. | [Motion blur done](reports/motion.md), others next |
| M6 | Color and output | Views and files agree with OpenColorIO. Deep EXR read by an independent program. | Planned |
| M7 | Proof | Reference scenes published with error, time and memory against Cycles. | Planned |
| M8 | Other frontends | The Render page works in the Svelte interface and Dioxus. The browser states its limits. | Planned |

M3 follows M2a so there is a place to see and use it. M4 to M6 can overlap with M2b and M2c where files are disjoint.

## Acceptance record

| Claim | Kind and environment | State |
| --- | --- | --- |
| 1 Nothing lost | integration, all frontends | pending |
| 2 Render page | user workflow, real window | pending |
| 3 GPU rendering for real scenes | integration, NVIDIA and Intel | [done](reports/gpu-path.md), also for [graphs and fog](reports/materials.md) |
| 4 Materials | contract against MaterialX 1.39.4 and analytic cases | partial, [limits](reports/materials.md#limits) |
| 5 Motion and effects | focused and reference pictures | partial, simple fog only |
| 6 Color and output | contract, external readers | partial |
| 7 Light maps | integration, Godot, Blender and Bevy | partial, no editor |
| 8 Dependable work | system, restart and memory limits | partial, CPU jobs only |
| 9 All frontends | user workflow for each | pending |
| 10 Proof | measured, required hardware | pending |

The [foundation record](reports/foundation.md) holds the evidence for the parts marked partial.

## Replan when

* The snapshot of a large scene for the traced view stalls editing.
* A device limit rules out the reef on the GPU.
* A material model needs a change to the project format.
* The parent falls so far behind `main` that merging it becomes a task in itself.
