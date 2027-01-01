# crates/scene/src/render_queue

## Purpose
Pictures, animations and light maps that are made one after another while the artist goes on.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | The list of jobs, its commands and what interfaces are told. |
| `worker.rs` | The thread of the running job: progress, pause and giving up. |
| `bake.rs` | Light on the selected objects as textures. |
| `tests.rs` | Order, failures, pauses and a light map from command to file. |

## Problem
A picture or animation takes minutes to hours. File work of the project allows one operation at a time, so saving had to wait for it.

## Constraints
- A job shows the scene as it was when it was added.
- A job that fails or breaks must not stop the ones after it.
- The editor keeps half of the processor.

## Decision
Adding a job copies the scene at once. Each job is a closure that tells its progress. A pause holds it at the next such call, so its thread rests and nothing is lost. Files are published as a whole at the end, and an unfinished job leaves none.

## Alternatives Rejected
- Taking the scene when a job begins: the picture would depend on what the artist happens to do then.
- Several jobs at once: each would be slower, and two large scenes may not fit into memory.

## Invariants
- Two open jobs never save the same file.

## Revisit Triggers
- Jobs have to go on after a restart.
- Many waiting jobs of a large scene need too much memory. They could share what did not change.

## Dependencies
**Internal:** `export/tracer`, `export/publication`, `project_sequence.rs`, `pentimento-renderer`
**External:** `bevy`, `rayon`

## Related ADRs
None.
