# ui/src/lib/components/studio/graph

## Purpose
Live materials: an editor for node graphs, and the list of masks that are worked out
from the shape of an object.

## Contents
| File | Description |
|------|-------------|
| `GraphEditor.svelte` | Canvas with nodes and links: every gesture, shortcut and edit. |
| `NodeCard.svelte` | One node with its picture and sockets. |
| `NodeSettings.svelte` | Settings of the chosen node, beside the canvas. |
| `AddNodeMenu.svelte` | Searchable list of all nodes. |
| `MaskList.svelte` | Masks of a layer: add, order, switch and set. |
| `SettingField.svelte`, `ColorField.svelte`, `RampField.svelte` | Controls of settings. |
| `layout.ts` | Sizes of nodes, places of sockets, view and zoom. |

## Constraints
- The canvas is scaled by a transform, in which nothing fixed to the window works.
  Menus and settings therefore lie outside it.
- Node sizes come from `layout.ts` and not from the page, so links are right at once.
- See the constraints of `studio/README.md`.

## Decision
The editor is written for this program. The `@xyflow/svelte` version in the lockfile
is made for Svelte 4 and would bring its own look, focus handling and measuring.

## Invariants
- Nodes, sockets, settings, ranges and names come from the renderer's catalog.
- Components never keep a document. They hand a new one to the owner, who checks it,
  saves it and undoes it. Changes with the same `run` belong to one drag.
- Edits themselves are in `$lib/material-graph.ts`, without any interface.
