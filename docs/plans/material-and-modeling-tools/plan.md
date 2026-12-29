# Material, multiresolution, retopology and modeling tools

- Status: Complete. All six slices are integrated; what is left out is listed at the end.
- Objective: an artist can paint relief, build materials from live procedural masks and
  node graphs, sculpt at several resolutions, guide a remesh with drawn lines, model with
  polygons, and light and import their own objects. Everything survives undo, Save and Open,
  and stays usable on objects of millions of faces.
- Base: `69ea2e1` on `feature/paint-sculpt-tools`. Integration owner: the main session.

## Slices

Each slice is prepared on a branch of its own and merged into the base branch in this order
when its checks pass.

| Slice | Outcome | Owns |
| --- | --- | --- |
| Height | Brushes and fills raise or lower a height on UV layers; it shades as relief and exports as height and normal maps | `painting/{material,stroke_paint,uv_layers,surface_fill}.rs`, `scene/{material_paint,paint_export}.rs` |
| Materials | Live, stackable masks from geometry, and layers filled by a node graph of 3D procedurals | `painting/src/procedural/`, `ui/.../studio/graph/` |
| Levels | Multiresolution sculpting: add, step down, step up, delete levels | `sculpting/src/levels/`, sculpt session and panel |
| Flow | Remesh to even quads whose edges follow curvature and drawn guide lines | `sculpting/src/operations/flow/`, guide input in Sculpt mode |
| Modeling | Move, extrude, inset, cut, knife, merge, bevel and delete in Edit mesh mode | `painting/src/half_edge/`, `scene/mesh_edit*` |
| Look | Import of glTF, OBJ and STL; placed lights, HDRI surroundings, exposure | `scene/src/{import,lights}*`, `scene/lighting.rs` |

## Decisions

- The Svelte workspace (CEF and Electron) receives all new controls. The egui and Dioxus
  workspaces must keep building, keep their existing controls, and never show a control
  without function.
- New project data are optional fields with a default, so every existing project opens
  unchanged and a project that uses no new feature is written as before. Large arrays use
  `painting::pixel_codec`.
- Untrusted files (projects, models, images) are bounded and validated before memory is
  allocated from their numbers, and a failed import or Open changes nothing.
- Existing exact-geometry guarantees of sculpting and the tolerance contracts stay as they are.

## Acceptance

Per slice: focused tests at the owning crate, a scene test through the real commands with
undo and Save/Open, clippy without new errors, the Svelte checks, and a session in the
running CEF application by the integration owner. Performance claims are measured at five
million faces where the feature works on sculpts, and at 2048 texels a side for paint.

## Coverage after the first implementation

The [follow-up work](../lifted-limits/plan.md) covers painted height in sculpting
and geometry, shadows of area lights, mesh capacity, material updates and
the egui workspace.

- Supported OBJ, PLY and glTF imports carry vertex colours. The [animation
  workflow](../../agent-api.md#rigging-and-animation) covers skeletons,
  clips, shape keys and GLB export.
- Pictures with a transparent background have no depth of field.
- Bevel refuses some corners and the knife refuses cuts that cross themselves; both say so.
- Dioxus has a [graph editor](../../../crates/dioxus-ui/src/components/graph/mod.rs),
  light and environment controls and the same native import menu as egui.
  The [desktop workflow](../../../tests/agent/desktop_roundtrip.py) compares
  the rendered scene, camera edit and saved project between hosts.
