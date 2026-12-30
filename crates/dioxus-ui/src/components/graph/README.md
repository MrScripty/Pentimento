# crates/dioxus-ui/src/components/graph

## Purpose
The dock below the scene that edits the graph of a material or mask.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | The dock: which graph is open and whose it is, its height and its title. |
| `canvas.rs` | Nodes, sockets and links, cut off at the edge of the dock. |
| `input.rs` | Turns pointer positions and keys of the window into actions on the canvas. |
| `fields.rs` | One setting of each kind, also for masks. |
| `graph.css` | Appearance of the dock. |

## Problem
The editor has to behave like the one of egui, though its cards are elements of a document.

## Constraints
- Only visible cards become elements, as a graph may have a hundred nodes.
- Links and hit tests need the same path and the same places of sockets.

## Decision
Hit tests, selection and edits of documents come from `frontend_core`, which egui uses
too. This folder only draws and translates input.

## Alternatives Rejected
- Edits of its own: the two native interfaces would come to differ.

## Invariants
- The renderer owns the graph and its history.
- A gesture keeps the pointer until the button is let go.

## Revisit Triggers
- Nodes get groups or comments.

## Dependencies
**Internal:** `bridge.rs`, `pentimento-frontend-core`, `pentimento-ipc`
**External:** Dioxus

## Related ADRs
- `ADR-001` active frontends and contract ownership.
