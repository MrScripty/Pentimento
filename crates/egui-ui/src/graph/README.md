# crates/egui-ui/src/graph

## Purpose
The editor for the graph of a material or mask, below the object, and the list of masks.
The graph belongs to a layer, or in Object mode to the material of the whole object.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | The pane: which graph it shows and whose it is, its height and its title. |
| `editor.rs` | What is chosen and under way, and every edit. |
| `canvas.rs` | Drawing the graph, and the pointer and keys on it. |
| `node.rs` | One node with its picture and sockets. |
| `add_node.rs` | The menu of nodes with its search. |
| `settings.rs` | Settings of the chosen node. |
| `field.rs`, `ramp.rs` | One setting of each kind, also for masks. |
| `masks.rs` | Masks of a layer, in the paint dock. |

## Problem
A graph is edited with precise gestures at any zoom, may have a hundred nodes, and
belongs to the renderer.

## Constraints
- Dragging and panning have to follow the pointer in every frame.
- Everything can be done with the keyboard.

## Decision
The canvas is one area that takes the pointer; what lies under it is found from
`frontend_core::graph_layout`. Nodes and sockets are only made known to the keyboard and
to assistive technology. A move or link is drawn from a changed copy and handed over
once, when the button is let go. Edits of documents are in
`frontend_core::material_graph`, and undoing is the history of the object.

## Alternatives Rejected
- A widget for each node: overlapping nodes and links under them would compete for the pointer.
- A history of its own: undo in the scene and in the editor would disagree.

## Invariants
- `Editor` keeps no copy of the graph.
- Nodes outside the canvas are not drawn, but can be reached with Tab.
- The scene never sees keys while the canvas has the keyboard.

## Revisit Triggers
- Nodes get groups or comments.

## Dependencies
**Internal:** `widgets/`, `pictures.rs`, `pentimento-frontend-core`
**External:** `egui`

## Related ADRs
None.
