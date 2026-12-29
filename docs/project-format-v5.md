# Project format v5

A layer that fills itself is stored as its recipe: the nodes of its material, its masks and
their settings. What comes out of them, a set of maps as large as the texture, is not in the
file. Opening works it out again. A material is a few kilobytes that way instead of tens of
megabytes.

Everything else is as in [v4](project-format-v4.md): the same container, the same document
and the same limits. The limit on pixels counts the maps that the recipes will fill.

## What is left out

For a layer in `uv_layers.layers` with `live`:

| The layer | Left out | Stored |
| --- | --- | --- |
| A material fills it (`live.graph`) | `pixels`, `material`, `height`, `shading`, `live_mask` | `live`, the painted `mask`, name, blend mode, opacity |
| Painted, and masked by the shape of the object (`live.masks` alone) | `live_mask` | everything a person painted, and `live` |
| Painted, or turned into paint with **Bake to paint** | nothing | everything |

- The maps follow from the recipe, the painted mask, the layers below, the object with its
  place and size, and the sun, and all of these are in the project.
- `pixels` may be missing only where a material fills the layer. Then the other maps have to
  be missing as well. Anything else is refused.
- A layer that would not come back keeps its maps, for example when its object can no
  longer carry paint. It is then stored as in v4.

The maps are worked out by the version of the editor that opens the file. If a later version
changes what a node does, the material changes with it. **Bake to paint** keeps a material as
it is for good.

## Which number a file has

A file has version 5, in its header and in `version`, if some layer leaves out its maps.
Otherwise it has version 4.

An editor from before v5 looks at the number before anything else. It answers
"Unsupported Pentimento project version 5 (supported: 1,2,3,4)", and keeps the scene and the
file as they are. It never shows an object without its materials. To open a project there,
bake its material layers and masks first.

A v4 file with maps opens as before and shows them at once. The next save leaves them out.

## Opening

The scene shows as soon as the file is read. Materials then fill in one after the other: first
the object that is being painted, then what the view shows, then the rest. The bar at the top
says how many are there. `MaterialProgress` carries the two numbers to every interface.

During that time:

- Painting, sculpting and changing layers work. A layer that is still empty shows what lies
  below it.
- Saving works and loses nothing, because the file holds no maps.
- Exporting a model or images, baking and merging a layer that is not finished are refused
  with its name. Nothing is written.
- **Save picture** waits until all materials are there.
- Closing the editor loses nothing.

The first result comes from the graphics card where that is possible. The processor confirms
it, and its numbers are the same on every machine: a confirmed material is the same to the
last bit as before it was saved.
