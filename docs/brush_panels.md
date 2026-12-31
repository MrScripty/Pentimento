# Painting and sculpting workspaces

Paint and Sculpt each have their own workspace: tools in a strip at the left, the
options of the chosen tool along the top, and a dock at the right for colors,
brushes, layers and whole-model operations. The Svelte interface (CEF, the default,
and Electron), the egui one and the Dioxus one show the same tools, because names,
hints, shortcuts, icons and brush previews all come from the renderer.

Switch with the mode buttons in the title bar. Shift+Tab enters painting. The egui
interface also has a [Render page](https://github.com/MrScripty/Pentimento/blob/main/docs/render-page.md) for light and look.

## Painting

The same tools work on a flat canvas and directly on objects.

| Tool | Key | What it does |
|------|-----|--------------|
| Brush | B | Paints. Shift-click joins to the last stroke with a straight line. |
| Eraser | E | Removes paint. |
| Smudge | S | Drags wet paint along. |
| Blur, Sharpen | J, K | Soften or bring out detail. |
| Clone | C | Copies paint from the place set by Ctrl-click. |
| Dodge, Burn | O, U | Lighten or darken. |
| Fill | F | Fills similar color, everything, a flat side, a part or a UV island. |
| Gradient | G | Drag from the current color to the second one, or to nothing. |
| Pick color | I | Takes a color. Holding Alt does this with any tool. |

`[` and `]` change the size and, with Shift, the hardness. Digits set the opacity:
`5` is 50% and `0` is 100%. `X` swaps the two colors. Ctrl+Z and Ctrl+Shift+Z undo
and redo. Escape cancels a stroke.

**Brush.** Nine tips, shown as strokes drawn by the paint engine itself. Size,
opacity (the most one stroke covers), flow (what one dab adds), hardness, spacing,
angle, roundness, following the path, scatter, jitter of size, flow, angle and
color, grain, and pressure for size and flow. Brushes can be saved by name.

**Strokes.** Mirroring over the X, Y and Z axes, a stabilizer that trails the
pointer like a string, and a blend mode for the brush.

**Layers.** Opacity, 18 blend modes, visibility, lock, transparency lock, masks,
duplicate, merge down, reorder and rename. Painting a mask shows in greys.

**Whole layer.** Fill, clear, eight adjustments (invert, brightness and contrast,
hue and saturation, levels, blur, sharpen, noise, posterize), and on objects a
fill or mask by surface shape: edges, cavities, upward sides, height or noise.
Texture size can be changed at any time; every layer is carried over.

**Layers that fill themselves** (objects only). A material layer is filled by a node
graph, and any layer can have automatic masks from the shape of the object. See
[3D surface painting](surface_painting.md).

**Material** (objects only). A stroke or fill can lay roughness and metalness with
the color or without it. See [3D surface painting](surface_painting.md).

**Export** writes PNG images to a folder and never replaces a file. Objects give
their color as shown, and roughness and metalness once painted.

## Saved brushes

Paint and sculpt brushes are saved separately in one versioned file:
`$XDG_CONFIG_HOME/pentimento/brush-presets.json` (or `$HOME/.config`) on Linux,
`~/Library/Application Support` on macOS and `%APPDATA%` on Windows.
`PENTIMENTO_BRUSH_PRESETS_PATH` overrides the path. Saving takes a lock and replaces
the file atomically. A damaged or newer file is left alone, and an edit made by
another program blocks further changes until restart. Limits are 64 brushes per
mode, 64 characters per name and 1 MiB. Brushes saved by older versions open with
the new settings at their defaults.

## Input and ownership

- The renderer owns all brush, layer and tool settings. Panels show its last report
  and send commands; a reload asks for the state again.
- Every panel over the viewport publishes its rectangle, so strokes stop at it.
  A drag that starts on a control stays with it until release. Text fields take the
  keyboard; sliders and buttons leave shortcuts to the viewport.
- Settings cannot change during a stroke. A refused command is reported and the
  panel returns to the accepted value.
- The embedded browser draws offscreen and never shows native drop-downs, tooltips
  or color dialogs, so the interface brings its own.

## Checks

- `npm run lint:a11y`, `npm test`, `npm run test:ui:browser`.
- `cargo test -p pentimento-scene --all-features` runs commands through to pixels
  and mesh positions.
- `cargo test -p pentimento-egui-ui` drives the egui panels without a window.
