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

A pen supplies pressure from the first dab on the canvas, on objects and in
Sculpt. The first contact owns the stroke until it ends. A second finger
cannot take it over. A mouse or a device without pressure uses full pressure.
The pressure controls in the brush settings determine what changes.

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
geometry and its outline do not change unless the object is displaced, see below. A mesh without tangents gets them with its
first relief. Adjust > Height from sculpted detail fills the layer with what the sculpted levels
above the shown one add to it, so a light object can look like the full sculpt. Where
the sculpt is finer than the texture, its height is averaged.

Export writes a 16-bit height image, whose middle gray is the surface,
and a 16-bit normal map with green pointing up the texture.

## Displacement

**Painted height** in the dock of Object, Paint and Sculpt mode chooses for each object how
its height is shown: not at all, as light and shade, or as real shape. **Strength** scales
it; 1 is the height as painted and less than zero turns hills into hollows. The choice is
saved with the object and undone in Object mode.

With **Real shape** the surface on screen moves, and so do its outline, shadows,
highlighted border and saved pictures. The object itself keeps its geometry, paint and
texture coordinates. All copies of a vertex at texture seams and hard edges move to the
same place, so nothing opens. An object with few triangles is shown with more of them, up
to one for every two texels or two million (**More triangles on screen**); what is still
finer is shown by the normal map. That map holds the whole slope of the height and the
moved triangles keep their old normals, so no slope counts twice.

The tools meet the surface that is seen. A press lands on the hill under the cursor, and
the paint goes to the texels of that hill. The brush keeps its size in centimetres along
the real surface below, so a dab on a steep displaced side looks stretched on screen.
Choosing objects, canvas projection and the brush outline use the shown surface as well.
In Sculpt mode the pointer also meets the shown surface, and the stroke works on the
geometry below that point; the paint moves along with it. Edit mesh shows and edits the
geometry itself, without displacement.

**Bake into geometry** makes the height, times its strength, part of the object. The detail
is the object's own, or each triangle is split in four as often as wanted, which does not
change its shape before it moves. It is one undo step for geometry and paint together.

- The height is taken off all visible layers, or kept but switched off, so it never shows
  twice. Colour, roughness, metalness and masks stay. Hidden layers keep their height,
  since it was not part of what was shown.
- A live material layer stays live, and its height is switched off in its material node.
  Turning that on again adds the height to the new surface. Like after any change of the
  shape, the layer is worked out again: colours stay in place, but patterns and masks that
  look for edges and creases now find those of the baked height too. **Bake to paint**
  before keeps them as they were.
- An object with sculpted levels gets a new highest level for each split. Without splits its
  shown level moves, like after a stroke. Polygons made in Edit mesh stay polygons: each
  split makes four-sided faces, and the wireframe of a quad remesh keeps its quads.
- Other objects that share the mesh are not changed.
- The undo steps that the paint had before are gone, like after a remesh. In Paint mode,
  undo takes back the bake once the strokes made after it are undone.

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

A project holds the settings of such a layer and not its texture, so files stay small.
After opening one, the scene shows at once and its materials fill in one after the other,
what the view shows first; the bar at the top says how many are there. Go on working in the
meantime. Exporting, baking and merging are refused until the layers they need are there,
and **Save picture** waits for all of them. A layer that has to look the same in every later
version is best baked to paint.

Lengths are centimetres in the scene, so an object that is scaled gets more of a
pattern and not a larger one.

## Surfaces

A graph can also say how a material takes light. A node from **Shading** gives a surface,
which goes into the input **Surface** of the material and then stands for its color,
roughness and metal:

- **Standard** is an ordinary surface, with the strength of its reflections.
- **Skin and wax** lets light in, which spreads below the surface and comes out nearby.
  **Reach** is how far it goes, in centimetres in the scene, and each color goes as far as
  its share in the color of the spread light. Thin parts glow when light is behind them.
- **Thin leaf** is a sheet that light goes through. A leaf modeled with two sides needs its
  thickness, so that light reaches the other one.
- **Mix surfaces** goes from one to another by an amount or a mask.

Every setting takes a pattern. Such a layer can be masked, faded, painted over and merged
like any other. Paint without a word about shading leaves the shading below it as it is, so
a tattoo does not turn skin into plaster. **Bake to paint** keeps the shading, too.

An object can be made of the same nodes without entering Paint: **Make it of nodes** in the
section Material. They hold for the whole object, need no texture and lie below all layers.
For anything that differs from place to place, add a material layer.

Light spreads by what the camera sees, and needs a graphics card that lets a material read
32 textures. Without that, only the reflections of a surface are shown. Transparent
materials do not scatter. glTF files get the thin sheets that are the same everywhere; the
format has no words for light that spreads.

## Layers and size

An object starts with one layer at the texture size its material suggests, 1024 by
1024 without a texture. The layers of an object hold 4 GiB together. For each texel,
colour takes 16 bytes, roughness and metal together 16, and height, each mask and each
property of shading that differs from place to place 4. At
4096 texels a side that is room for 16 layers of plain colour, or for five that have all
of it. A smaller texture has room for more, up to 64 layers. Changing the size resamples
along the surface, so charts do not bleed into each other.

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
- crates/scene/src/asset_changes.rs: which pictures and meshes changed, so that
  only those are compared
- crates/scene/src/paint_receivers.rs: which objects can be painted, and storage
- crates/scene/src/mesh_painting_system.rs: strokes, history, texture updates
- crates/scene/src/live_layers.rs, live_pictures.rs: keeping live layers up to date,
  and pictures of nodes
- crates/painting/src/displacement/, crates/scene/src/painted_height/: moving the shown
  surface by the height, and baking it
- crates/scene/src/material_paint.rs: showing painted roughness and metalness
- crates/painting/src/shading.rs, crates/scene/src/surface_shading.rs: how layers and objects
  take light, and what the renderer gets of it
- crates/scene/src/look/scattering/: light that spreads below a surface

History keeps only the atlas tiles or spans a stroke changed. Texture updates copy
only changed rectangles into the image.

## Verification

- cargo test -p painting --lib
- cargo test --release -p painting --lib -- --ignored --nocapture benchmark_surface_dabs
