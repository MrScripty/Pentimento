# crates/egui-ui/src/object/timeline

## Purpose
The parts of the timeline in the Object dock. `../timeline.rs` chooses the object and
clip, and holds the playhead.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `ruler.rs` | The ruler of time with its keys, and stepping from key to key. |
| `timing.rs` | Setting, moving and deleting keys, and the settings of a clip. |
| `curve.rs` | How a track goes from key to key, with a pair of tangents. |
| `skin.rs` | The brush for the weights of bones. |

## Problem
Curves and weights belong to the engine, while an artist tries out numbers before
applying them.

## Constraints
- Key times are kept as `f32`. Some cannot be entered exactly as milliseconds.

## Decision
Numbers stay in a draft until they are applied. An edit of several keys, or of both
tangents, is one command and so one step to undo. The ruler snaps to the times that the
keys really have.

## Alternatives Rejected
- Rounding times to milliseconds: such keys could not be found again to move or delete them.

## Invariants
- Only the engine writes curves and weights.

## Revisit Triggers
- Keys of several objects are edited together.

## Dependencies
**Internal:** `widgets/`, `pentimento-ipc`
**External:** `egui`

## Related ADRs
None.
