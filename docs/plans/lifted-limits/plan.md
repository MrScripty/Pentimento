# Lifting the limits of the material and modeling tools

- Status: Active.
- Objective: remove what `../material-and-modeling-tools/plan.md` left out: painted height
  works while sculpting and becomes geometry, area lights cast shadows, no tool caps the
  amount of geometry, materials update ten times faster, and the egui workspace offers
  everything that the Svelte workspace does.
- Base: `5741230` on `feature/paint-sculpt-tools`. Integration owner: the main session.

## Slices

| Slice | Outcome | Owns |
| --- | --- | --- |
| Displacement | A switch shows painted height while sculpting. An object can be displaced by its painted height without changing its geometry, with an amount and a switch, and that displacement can be baked into real geometry | `scene/painted_relief.rs`, `painting/relief.rs`, a new displacement module, the parts of `sculpt_mode/` that show the surface |
| Area shadows | Area lights cast soft shadows in the viewport and in saved pictures | `scene/look/lights.rs`, a new shadow module and its shaders |
| Geometry | Mesh editing, sculpting, import and projects take any amount of geometry that memory holds | `scene/mesh_edit/`, `painting/poly_mesh/`, `painting/half_edge/`, `sculpting/operations/`, `scene/import/` |
| Speed | A changed material shows ten times sooner | `painting/procedural/`, `painting/live_layer.rs`, `scene/live_layers.rs`, `scene/live_pictures.rs` |
| egui | Every control of the Svelte workspace exists in the egui workspace | `egui-ui/`, `frontend-core/` |

## Decisions

- Five million faces is a performance target, not a limit. Work on larger objects may take
  longer. It is refused only if the memory it needs is not available, before that memory is
  requested, and the message says so. Counts from untrusted files are still checked against
  the size of the file before anything is allocated from them.
- The temporary displacement belongs to the object, is saved with the project and can be
  undone. Geometry, paint and texture coordinates stay as they are until it is baked.
- Baking a displacement is one undo step for geometry and paint together, and offers to
  keep or clear the painted height. Cleared height must not remain visible twice.
- The CPU evaluator of materials stays as the reference and for machines without a suitable
  graphics card. A faster way must look the same within a stated tolerance.
- Each slice adds its controls to the Svelte workspace. The egui slice adds all of them to egui.
- New project data are optional fields with a default.

## Acceptance

Per slice: focused tests at the owning crate, a scene test through the real commands with
undo and Save/Open, clippy without new warnings, the Svelte checks, and a session in the
running application by the integration owner. The materials slice compares the time from a
changed setting to the visible result, before and after, on the same machine: 99,000
triangles and 2048 texels a side, for Wood, Ceramic tiles, Marble and Mossy rock.
