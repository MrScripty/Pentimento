# crates/egui-ui/src/render

## Purpose
Parts of the Render page that no other page has. `render.rs` beside this folder arranges them.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `cameras.rs` | The list of views that the project keeps. |
| `mixer.rs` | The Light Mixer: strength and tint of each light and group. |
| `queue.rs` | Jobs of the render queue, and baking light. |
| `snapshots.rs` | Kept pictures of the traced view, and the divider for comparing them. |

## Problem
Lighting is judged side by side, and from the same place again.

## Constraints
- The divider lies over the scene. Its handle must not count as a panel, which would make the traced part smaller, so it is small and touches no edge.

## Decision
The renderer owns snapshots and cameras. This folder only shows them and asks for changes.

## Alternatives Rejected
- Keeping pictures in the interface: they would be copied between graphics card and memory, and could not bring back their lights.

## Invariants
- A name that is being typed is the only state here.

## Revisit Triggers
- Another interface gets the page and can share the lists.

## Dependencies
**Internal:** `widgets/`, `pentimento-ipc`
**External:** `egui`

## Related ADRs
None.
