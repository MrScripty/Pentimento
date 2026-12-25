# crates/frontend-core/src/material_graph

## Purpose
The parts of `material_graph.rs`: documents of graphs and masks as native interfaces
edit them.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `catalog.rs` | Kinds of nodes and masks, and their settings, as the renderer sends them. |
| `tests.rs` | Edits against the catalog that the browser tests use, too. |

## Problem
The renderer describes nodes in a catalog, and interfaces must not know any of them.

## Constraints
- The JSON has to stay what `painting` reads and what `ui/src/lib/material-graph.ts` writes.

## Decision
Values equal to their start are left out, as in saved files. Every edit gives a new
document.

## Alternatives Rejected
- Using the types of `painting`: interfaces would then depend on the paint engine.

## Invariants
- A graph that an edit returns has one end, no cycle and one link for each input.

## Revisit Triggers
- The catalog gets kinds of settings that are not known here.

## Dependencies
**External:** `serde`, `serde_json`

## Related ADRs
None.
