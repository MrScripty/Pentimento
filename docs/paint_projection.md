# Canvas projection painting

Projection painting transfers the active 2D canvas to UV-mapped scene meshes.
The native scene plugin implements the same path for supported frontends.

## User workflow

1. Choose **Paint**, then **Canvas**. A canvas is created in front of the camera
   if the scene has none.
2. Paint on the canvas using the brush and layer tools.
3. Use **Project canvas onto objects** to refresh that canvas's projection once, or enable
   **Live Projection** to refresh it when its composited pixels change.
4. In live mode, canvas erase, stroke cancel, undo, layer opacity, and visibility
   changes are reflected on the mesh. Each canvas retains its own projection
   layer. Repeating Project does not repeatedly darken translucent paint.

Projection layers are composited in canvas creation order. Refreshing a canvas
replaces that canvas's previous projection, including when its projection view
or a mesh moves. A canvas with a saved paint view keeps that view when the user
unlocks the camera to inspect the scene. A different canvas adds a separate layer. ClearProjection removes all
canvas projections from a mesh; ClearAllProjections removes them from every mesh.
A clear remains clear until source pixels, geometry, or the projection view
changes, or Project is explicitly used.

## Supported targets

Triangle-list meshes with a StandardMaterial receive projection. Their storage is
created by the first projection, at the size of an existing base texture (up to
2048×2048) or 1024×1024 without one. An object that is already painted directly
keeps its resolution. An explicit ProjectionTarget::uv_atlas overrides both.
Indexed and non-indexed triangles are supported. Canvas planes are excluded.
Hidden meshes are excluded; visible meshes without usable UVs still occlude
projection onto meshes behind them. Material front/back/no-culling settings are
respected for both receiving surfaces and occluders, using geometric winding
after world transforms, including reflected objects and inverted camera culling.
The lighting-only `double_sided` flag does not disable culling.

UV coordinates keep their existing meaning: v=0 addresses the top image row.
Atlas texels do not wrap beyond 0–1. When parts of an untextured object share
texture space, as the six sides of a cube do, the object gets its own copy of the
mesh with separate UV charts before the first paint, so paint on one side cannot
appear on another. Textured objects keep their UVs, including intended overlaps.
Nonuniform and reflected world transforms are supported. Surface normals use the
inverse-transpose transform.

PTex projection is unsupported. The compatibility placeholder rejects hits,
and the scene does not manufacture an approximate PTex atlas. Materials using
UV1 or a nonidentity UV transform are also left unchanged with a diagnostic.
Base textures must be CPU-readable RGBA8/BGRA8, in linear or sRGB format. If a
base image is unavailable or unsupported, the original material is preserved,
and pending paint is retained rather than silently destroying the texture.

## Data path

The ProjectionPaintingPlugin runs in PostUpdate after transform and inherited
visibility propagation and after the canvas pipeline's Update systems.

1. Extract/validate triangle geometry, preserving original vertices and UVs.
2. For each covered atlas texel, find its world position, intersect the camera
   ray with the canvas plane, and record the canvas pixels under it with their
   weights. Weights are bilinear when magnifying and average the whole footprint
   when minifying, so neither pixel steps nor sparkle appear. Two texels beyond
   each chart border continue the border's paint, which keeps texture filtering
   from showing seams.
3. Test the sample against the scene with a bounding-volume tree. Occluded texels
   and geometry in front of the canvas receive no projection. Paint fades out where
   the surface turns edge-on (cosine 0.1 to 0.03) instead of leaving long streaks.
   Use 3D surface painting for such areas.
4. Cache this atlas-to-canvas mapping until geometry, transforms, visibility,
   resolution, material culling, or projection view changes. Samples are grouped by
   128-pixel canvas tile. A stroke only re-evaluates texels fed by changed tiles.
5. Replace the active canvas's projection layer from the current composited
   canvas. Source snapshots prevent unnecessary work or repeated alpha blending.
6. Composite canvas projection layers, dirtying only changed atlas pixels.
7. Composite dirty image rectangles over the original material in linear color
   space, then encode sRGB RGBA8. All paint pixels are linear with associated
   (premultiplied) alpha; the image is written with straight alpha. Bevy owns Image extraction and GPU upload, so
   creating a texture before its GPU asset is ready does not lose updates.
8. Bind a private material copy only when paint exists. Unpainted texels preserve
   the original color/texture; clearing all paint restores the original handle.
   A mesh sharing its original material with another entity does not recolor it.
   Image changes also invalidate the private material binding so it samples the
   updated GPU texture view rather than a cached previous view.

The Image asset path updates changed CPU rectangles; Bevy may upload the full
image. This is not a custom partial-write GPU upload implementation.

## Relevant files

- crates/scene/src/projection_mapping.rs: atlas-to-canvas mapping, filtering,
  occlusion, grazing fade, benchmark
- crates/scene/src/projection_painting.rs: registration, sessions, per-canvas
  layers, material/image output, integration tests
- crates/scene/src/uv_layout.rs: separate UV charts for objects that need them
- crates/scene/src/projection_mode.rs: commands and enabled state
- crates/painting/src/projection_target.rs: UV storage and dirty regions
- crates/scene/src/painting_system.rs: source canvas pipeline and undo

## Verification

- cargo test -p painting projection_target
- cargo test -p pentimento-scene projection_ --lib
- cargo test --release -p pentimento-scene benchmark_mapping --lib -- --ignored --nocapture

Coverage includes UV corner orientation and inclusive edges, invalid UV rejection,
nonuniform normals, material-aware facing, reflected geometry, inverted-camera
culling, rasterization without holes, UV-less occluders, packed dirty
edge rectangles, live Image/material output, original/shared-material preservation,
repeat-project idempotence, command ordering, clear, source-stroke undo, and
material binding invalidation after image updates. These headless Bevy
system tests validate the CPU and asset path; rendered frontend acceptance is a
separate check.
