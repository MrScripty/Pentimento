# ui/src/lib/components/studio

## Purpose
The painting, sculpting and modeling workspace: a tool strip at the left, the options of the
chosen tool along the top, and a dock at the right with colors, brushes, layers,
mesh and mask controls.

## Contents
| File | Description |
|------|-------------|
| `Workspace.svelte` | Composes the workspace for the current mode. |
| `ToolStrip.svelte` | Grouped tools from the renderer's catalog. |
| `PaintOptions.svelte`, `SculptOptions.svelte` | Options of the chosen tool. |
| `PaintOperations.svelte`, `Card.svelte` | Whole-layer fills, adjustments, texture size and export. |
| `ColorPicker.svelte`, `MaskShade.svelte`, `BrushShelf.svelte`, `BrushSettings.svelte`, `MaterialPanel.svelte` | Color, brush choice with engine-drawn samples, brush dynamics, material channels. |
| `LayerPanel.svelte`, `CanvasPanel.svelte` | Layers of a canvas or an object; projection. |
| `MaterialGallery.svelte`, `LiveLayer.svelte`, `GraphPane.svelte` | Layers that fill themselves: materials to start from, masks and baking, and the pane below the object that holds any graph. |
| `SculptLevels.svelte` | Detail levels of the sculpted object. |
| `SculptPanel.svelte` | Falloff, detail, remeshing, mask, filters and shading. |
| `FlowSection.svelte`, `ReduceControls.svelte`, `RebuildPreview.svelte` | Rebuilding from four-sided faces and the guides for them, taking faces out, and trying both on the object before applying. |
| `graph/` | Node graphs of live materials and stacks of live masks. |
| `ModelOptions.svelte`, `ModelPanel.svelte`, `LastOperation.svelte`, `ModelMenu.svelte` | Mesh edit mode: kind of selection, actions, numbers of the last operation, and menus that keys open at the pointer. |
| `HeightSection.svelte` | How painted height is shown, and baking it into geometry; in the docks of Object, Paint and Sculpt. |
| `MaterialSection.svelte`, `LightsSection.svelte`, `SurroundingsSection.svelte`, `MediumSection.svelte`, `CameraSection.svelte` | Object mode's dock, composed by `../SidePanel.svelte`. |
| `HueField.svelte`, `Swatch.svelte`, `Slider.svelte`, `Menu.svelte`, `Choice.svelte`, `Check.svelte`, `Mirror.svelte`, `History.svelte`, `Section.svelte`, `Icon.svelte` | Shared controls. |

## Constraints
- The native host renders this page offscreen and never shows the browser's own
  drop-downs, tooltips or color dialog. Use `Menu`, `tooltip` and `ColorPicker`;
  do not use `<select>`, `title` or `<input type="color">` here.
- Everything over the viewport needs a `data-ui-region`, so strokes stop at it.
- Greys are neutral on purpose: a tinted interface changes how colors are judged.

## Invariants
- Components show `studio` and `look`, the renderer's last reports, and only send commands.
  `$lib/live-layer.svelte.ts` and `$lib/object-surface.svelte.ts` alone show edits before
  they are reported.
- Keys of mesh edit mode belong to the renderer. Its menus show the letters and do
  not take the keyboard.
- Tools, tips, blend modes and their names come from the catalog.
