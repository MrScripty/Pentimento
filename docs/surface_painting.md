# 3D surface painting

The **3D surface** paint target brushes directly on objects. The brush exists in
the scene: its size is in centimetres (one scene unit is one metre) and its shape
follows the object. The camera is only used to find the point under the cursor.
Nothing is projected, so a side that is nearly edge-on to the view gets the same
round, unstretched dabs as one facing it.

## Using it

1. Choose **Paint** in the mode switcher, or press Shift+Tab. Without an open
   canvas, painting starts on the 3D surface.
2. Press on any object. The outline under the cursor lies on the surface and shows
   the real extent of the next dab.
   A drag that begins beside an object paints from where it first meets it.
3. `[` and `]` change the size. `B` and `E` take the brush and the eraser; see
   [the workspaces](brush_panels.md) for every tool. Escape cancels the current
   stroke. Ctrl+Z and Ctrl+Shift+Z undo and redo.

The canvas and the 3D brush share one color. Each keeps its own size and tip, since
one is measured in pixels and the other in centimetres.

Any triangle mesh with a StandardMaterial can be painted. Storage is created by the
first stroke. Objects without UVs, or whose parts share texture space, get their own
copy of the mesh with separate UV charts first, and their textures are redrawn to fit.

## How a dab is mapped

- The hit point is the brush centre. Its tangent plane carries the brush image.
- The neighbourhood is unrolled across triangle edges, giving each surface point a
  distance and direction from the centre measured along the surface (a logarithmic
  map). Brush falloff uses that distance. On a flat face it is an exact circle; on
  a curved one it wraps with the least stretching a flat image can have. Parts
  that are close in space but not connected, such as the other side of a thin
  wall, are not painted.
- Every atlas texel of the covered triangles is evaluated at its own surface point.
  UV scale, rotation, mirroring and chart borders therefore do not affect the shape.
- Dabs are spaced by distance travelled along the surface, not by screen distance.
- The rim is antialiased against the texel size, and two texels beyond each chart
  border repeat the border's paint, so filtering does not reveal seams.

A brush much larger than the curvature radius cannot be flattened without some
stretching. The unrolling keeps distances from the centre correct there and leaves
the remaining distortion at the rim.

## Tools on the surface

Tools that read what is under the brush (Smudge, Blur, Sharpen, Clone) gather it onto
the brush itself first, using the same unrolled positions. They therefore work
across UV seams and never pick up a neighbouring chart.

Clone follows its own dab over the surface from the source point, so copying stays
aligned while both places curve. Mirrored strokes place a dab at the nearest point
of the mirrored position and lay nothing if the object has no surface there.

Fills by shape look at the mesh, not the texture. Edges and cavities come from
curvature averaged over the chosen size.

## Material

A layer can hold roughness and metalness beside its color, each with its own
coverage. Painting only one leaves the other, and the object's own values, showing
through. Layer opacity and masks apply to both; blend modes apply to color only.
The eraser and Clear remove them, unless the layer's transparency is locked.
Smudge, Blur and the other retouching tools leave them alone.

They are shown through one texture, roughness in green and metalness in blue, that
an object gets with its first painted material. Undoing back to before that returns
the object to its own material. Saving stores the layers and the object's own values.

## Height

A layer can also hold height: one length for each texel along the surface normal, in
the object's own units. The panels show it in millimeters. A stroke either adds its
height, no more than once wherever it crosses itself, or brings the surface to a
level. Holding Ctrl digs instead of raising. The heights of all visible layers add up,
weakened by their opacity and masks. While height is being painted, Smudge, Blur,
Sharpen and Clone rework it as they rework color, and so across UV seams.

Height shows as a normal map, worked out from its slope on the object
(crates/painting/src/relief.rs), and is added to the normal map the object came with.
Because it is a length, a bump looks equally steep however large its chart is, and the
geometry and its outline do not change. A mesh without tangents gets them with its
first relief. Adjust > Height from sculpted detail fills the layer with what the sculpted levels
above the shown one add to it, so a light object can look like the full sculpt. Where
the sculpt is finer than the texture, its height is averaged.

Export writes a 16-bit height image, whose middle gray is the surface,
and a 16-bit normal map with green pointing up the texture.

## Layers that fill themselves

A material layer is filled by a graph of patterns that are worked out from the shape
of the object: noise, wood, bricks, worn edges, dirt in corners. **New material
layer** in the layer bar offers materials to start from; **Edit material** opens the
graph below the object. A material gives color, roughness, metalness and height.

Every layer, painted or not, can have automatic masks: edges, creases, a direction,
hidden corners, thin places, light and shadow, height in the scene, patches, cracks,
scratches, the mask painted by hand, or a graph. They are joined from the bottom up.
A painted mask holds the result back, unless **Painted by hand** is one of the
automatic masks and so has a place of its own.

These layers follow what they are made from. They are worked out again when a setting,
the shape, a paint they use or, for masks that look at the scene, the place of the
object or the sun changes. That happens beside the work: the layer keeps showing its
last state until the new one is ready. Settings are what is saved and undone.
**Bake to paint** makes the present state ordinary paint and an ordinary mask.

Lengths are centimetres in the scene, so an object that is scaled gets more of a
pattern and not a larger one.

## Layers and size

An object starts with one layer at the texture size its material suggests, 1024 by
1024 without a texture. The layers of an object hold 67 million texels together,
masks, material and height included: 64 layers at 1K, 16 at 2K or 4 at 4K. Changing the size
resamples along the surface, so charts do not bleed into each other.

## Data path

- crates/painting/src/surface_mesh.rs: welded topology and ray queries
- crates/painting/src/surface_patch.rs: unrolling around the brush centre
- crates/painting/src/surface_brush.rs: texel evaluation, gutter, antialiasing
- crates/painting/src/stroke_paint.rs: what each tool does to covered texels
- crates/painting/src/surface_fill.rs: fills by area and by shape, resampling
- crates/painting/src/uv_layers.rs, material.rs: layers, material and their history
- crates/painting/src/procedural/, live_layer.rs: materials and automatic masks
- crates/painting/src/unwrap.rs: UV charts for meshes that need them
- crates/scene/src/surface_cache.rs: per-mesh surfaces shared by the tools
- crates/scene/src/paint_receivers.rs: which objects can be painted, and storage
- crates/scene/src/mesh_painting_system.rs: strokes, history, texture updates
- crates/scene/src/live_layers.rs, live_pictures.rs: keeping live layers up to date,
  and pictures of nodes
- crates/scene/src/material_paint.rs: showing painted roughness and metalness

History keeps only the atlas tiles or spans a stroke changed. Texture updates copy
only changed rectangles into the image.

## Verification

- cargo test -p painting --lib
- cargo test --release -p painting --lib -- --ignored --nocapture benchmark_surface_dabs
