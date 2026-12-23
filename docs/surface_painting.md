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
3. `[` and `]` change the size. `E` switches between brush and eraser. Escape
   cancels the current stroke. Ctrl+Z and Ctrl+Shift+Z undo and redo.

The canvas and the 3D brush share one colour. Each keeps its own size and tip, since
one is measured in pixels and the other in centimetres.

Any triangle mesh with a StandardMaterial can be painted. Storage is created by the
first stroke. Objects without UVs, or whose untextured parts share texture space,
get their own copy of the mesh with separate UV charts first.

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

## Data path

- crates/painting/src/surface_mesh.rs: welded topology and ray queries
- crates/painting/src/surface_patch.rs: unrolling around the brush centre
- crates/painting/src/surface_brush.rs: texel evaluation, gutter, antialiasing
- crates/painting/src/unwrap.rs: UV charts for meshes that need them
- crates/scene/src/surface_cache.rs: per-mesh surfaces shared by the tools
- crates/scene/src/paint_receivers.rs: which objects can be painted, and storage
- crates/scene/src/mesh_painting_system.rs: strokes, history, texture updates

History keeps only the atlas tiles or spans a stroke changed. Texture updates copy
only changed rectangles into the image.

## Verification

- cargo test -p painting --lib -- surface_ unwrap
- cargo test --release -p painting --lib -- --ignored --nocapture benchmark_surface_dabs
