# ui/src/lib/components/studio

## Purpose
The painting and sculpting workspace: a tool strip at the left, the options of the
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
| `MaterialGallery.svelte`, `LiveLayer.svelte`, `GraphPane.svelte` | Layers that fill themselves: materials to start from, masks and baking, the graph below the object. |
| `SculptLevels.svelte` | Detail levels of the sculpted object. |
| `SculptPanel.svelte` | Falloff, detail, remeshing, mask, filters and shading. |
| `graph/` | Node graphs of live materials and stacks of live masks. |
| `HueField.svelte`, `Slider.svelte`, `Menu.svelte`, `Choice.svelte`, `Check.svelte`, `Mirror.svelte`, `History.svelte`, `Section.svelte`, `Icon.svelte` | Shared controls. |

## Constraints
- The native host renders this page offscreen and never shows the browser's own
  drop-downs, tooltips or color dialog. Use `Menu`, `tooltip` and `ColorPicker`;
  do not use `<select>`, `title` or `<input type="color">` here.
- Everything over the viewport needs a `data-ui-region`, so strokes stop at it.
- Greys are neutral on purpose: a tinted interface changes how colors are judged.

## Invariants
- Components show `studio`, the renderer's last report, and only send commands.
  `$lib/live-layer.svelte.ts` alone shows edits before they are reported.
- Tools, tips, blend modes and their names come from the catalog.
