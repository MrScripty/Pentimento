# crates/egui-ui/src/modeling

## Purpose
Edit mesh mode: options along the top, tools at the left, the dock with actions and the
last operation, and the menus of keys such as X.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | All of the above. |

## Problem
The renderer reads the letters of this mode, also while a menu that it announced is open.

## Constraints
- A menu of a key must not take the keyboard.

## Decision
The menus of keys are plain areas, not popups: `bevy_egui` keeps the keyboard from the
scene as long as a popup is open. Actions and the numbers of the last operation come
from `frontend_core::modeling`.

## Alternatives Rejected
- Handling the letters here: tools and menus would then have two owners.

## Invariants
- Changing a number of the last operation sends the whole operation again.
- The last operation stands at the end, so that buttons keep their places.

## Revisit Triggers
- Meshes are edited in several objects at once.

## Dependencies
**Internal:** `widgets/`, `pentimento-frontend-core`, `pentimento-ipc`
**External:** `egui`

## Related ADRs
None.
