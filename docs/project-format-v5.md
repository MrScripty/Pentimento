# Project format v5

A live layer can store a recipe containing material nodes, masks and settings.
Opening regenerates the maps. This can reduce a material from tens of megabytes
to a few kilobytes.

The [v4 container and capacity rules](project-format-v4.md#capacity-and-compatibility)
still apply. There is no project-wide pixel quota. Opening checks the memory
needed for the working surfaces, including maps the recipes regenerate.
A small file can still require considerable memory to edit.

## What is left out

The following rules apply to each entry in `uv_layers.layers`.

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

A v4 file with maps opens as before and shows them at once. The next save
can omit the maps of live layers that the editor can rebuild.

## Opening

After the file opens, the editor fills in materials for the object being
painted first, followed by other visible objects and then the rest.
`MaterialProgress` supplies the counts for the progress bar.

- Painting, sculpting and changing layers work. A layer that is still empty shows what lies
  below it.
- Saving preserves recipes and any maps that must be kept.
- Exporting a model or images, baking and merging a layer that is not finished are refused
  with its name. Nothing is written.
- **Save picture** waits until all materials are there.
- Unsaved edits still require a save or an explicit discard.

The graphics card can provide an early preview. The CPU evaluator confirms
the result. See the [project measurements](performance/projects.md) and
[live material checks](performance/live-materials.md).
