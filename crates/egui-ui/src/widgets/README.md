# crates/egui-ui/src/widgets

## Purpose
The controls that every section is built from, drawn and behaving like those of the
Svelte workspace.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `mod.rs` | Tips, buttons, icon buttons, check boxes, choices side by side, mirror, history and text fields. |
| `slider.rs` | A bar that is dragged anywhere, shows its number and lets it be typed. |
| `dropdown.rs` | Menus of values and of actions, with keys, lines and disabled entries. |
| `color.rs` | A swatch with its hex value, and the field of hue, saturation and brightness. |
| `section.rs` | Foldable parts of the dock, and cards beside the work. |

## Problem
The controls that egui has look and behave differently from those of the reference: a
slider has a knob and a separate number field, a click takes the keyboard from the
scene, and a menu has no keyboard control.

## Constraints
- Typing in a field never reaches the scene, and nothing else keeps the keyboard.
- Each control has a name for assistive technology and a visible focus.

## Decision
Controls take the accepted value and return what the user asked for, or nothing. They
keep only what is under way, such as a drag or typed text, in egui's memory under
their own ID. A dragged bar shows where the pointer is until the report arrives, and
returns to the accepted value after a quarter of a second without one.

## Alternatives Rejected
- Styling the controls of egui: their layout cannot put a number inside the bar or keep a menu open for a second try.
- Keeping values in the controls: the renderer may refuse or change every value.

## Invariants
- A control returns a value only when the user changed something.
- A disabled control returns nothing.
- Two controls in the same place need different names or `push_id`, because the name makes the ID.

## Revisit Triggers
- A third kind of numeric input appears.

## Dependencies
**Internal:** `theme.rs`, `icons.rs`, `pentimento-frontend-core` for ranges and colors
**External:** `egui`

## Related ADRs
None.
