# Sculpt stroke safety and cost

A sculpt stroke is one transaction. It either ends as one undoable change or leaves
the mesh exactly as it was. Artists routinely push surfaces through each other, fold
them and squeeze faces flat, so none of that stops or undoes a stroke.

## What a stroke must preserve

`SculptingPipeline` rejects a stroke only when the mesh would become unusable:

- Positions and normals are finite.
- Half-edge connectivity is valid: live face cycles, reciprocal twins, and a single
  boundary path or interior cycle around every vertex, across chunk seams.
- Chunk identities are consistent, and every copy of a seam vertex is in the same place.

Self-intersection, near contact, overlapping sheets, and inverted or zero-area faces
are accepted, both in the imported mesh and as the result of a stroke. Tools and
refinement handle these locally: a face without area contributes no normal, a dab with
non-finite input or without radius does nothing, and a collapse that would break the
manifold or flip a face skips that edge.

Such a surface is an ordinary object everywhere else. Undo and Redo restore it exactly,
leaving sculpt mode keeps it, a project saves and opens it, and mesh edit accepts it.
Nothing repairs or merges it, so tools which need a solid without self-contact, such as
3D printing, need a separate cleanup step that Pentimento does not have.

An earlier version rolled back the whole stroke on any contact, near contact, inverted
or flat face, and when its collision search ran out of work. That promise is withdrawn.

Entering sculpt mode validates the whole mesh once. After that, the first input of a
stroke validates the mesh and keeps a checkpoint, and the end validates the result. Only
chunks which changed since the last validated mesh, and their seams, are examined. A
rejected stroke restores the geometry, IDs, chunk layout and vertex budget, emits no
replay packet, keeps Undo and Redo, and reports a typed reason. A mesh that is already
damaged at the first input is refused and left as it is. Editing the mesh outside the
pipeline makes history refuse it until `reset_history` admits it as a new baseline.

## Cost

Work per dab follows the brush footprint, not the size of the mesh.

- `ChunkedMesh` holds copy-on-write chunks of at most 3,000 to 20,000 faces, growing with
  the mesh, so five million faces are 664 chunks. A checkpoint, a history endpoint and the
  last validated mesh share every chunk that a stroke did not touch. Two snapshots sharing
  a chunk are equal there without comparing it.
- A chunk is an indexed triangle mesh with one array per attribute, the opposite edge of
  each edge, and one outgoing edge per vertex. Vertices on the border of a chunk exist in
  every chunk around them, linked by a sorted list. Nothing is looked up in a hash table.
- Chunks are worked on in parallel. Queries (brush, ray, seams) test the chunk boxes and
  then only the chunks they meet. The boxes are updated by each edit, so there is no
  separate index to rebuild.
- History charges a stroke for the chunks it replaced: 64 strokes and 2 GiB by default.

What remains proportional to the mesh: one test per chunk box and copying the table of
chunks for a checkpoint.

While sculpting, every chunk is drawn by an entity of its own below the object, and only
changed chunks upload. The object keeps its render mesh, hidden. Leaving sculpt mode joins
the chunks into one mesh and keeps the chunks with the object, so entering again costs
nothing unless the object was edited in between.

Objects of more than 20,000 faces are read and written on a thread. The object looks as
before until everything of the other side is there, including the texture layout, the normal
map and the displaced surface of painted height; then one frame replaces it all. Whatever
the user asks for meanwhile waits and follows in order, except strokes. Entering can be
called off with Esc or by choosing another mode. See `sculpt_mode/passage.rs`.

## Adaptive detail

Before a tool moves anything, `refine_region` splits every edge that is too long at the
brush, up to 16 passes, 2,048 splits per pass and 4,096 per dab, then removes the short
sides of slivers that a stroke squeezed together. Evenly fine triangles stay: a stroke
never coarsens detail that is already there. Where most triangles under the brush are finer
than strokes would make them, slivers stay too. They are the sides of small shapes there;
merging their vertices roughens the surface, and roughness grows with every stroke.

An edge on a chunk seam is split in both chunks at once. Edges are never made shorter than
1/48 of the brush radius, whatever the zoom. Chunks that grow past their limit are split at
once; small ones are merged when the stroke ends.

Up to one radius outside the brush, edges may be longer in proportion to their distance
from it. Without this gradual change, a large flat side would meet the brush in long
slivers, which shade badly and bend visibly.

## Hard edges

Entering sculpt mode joins the vertices of a cube's corner into one. A joined vertex
whose originals had different normals is marked `hard`:

- tools move it along the average of its sides,
- the display gives each side its own normal while the sides differ by more than 40
  degrees, so a cube keeps looking like a cube until a stroke rounds it off,
- refinement keeps hard edges straight and never collapses into them,
- the brush faces the side under the cursor instead of the average.

Vertex normals weight each face by its corner angle, so the way a flat side is
triangulated does not tilt them.

## Verification

    cargo test -p sculpting --features bevy
    cargo run -p sculpting --features bevy --release --example core_profile -- 5000000 3

The arguments are the number of faces and of trials. The profile prints the time to enter
and leave sculpt mode, of every step of a stroke, and of preparing a save. It measures the
CPU engine, not input latency or drawing.
[Measurements at five million faces](sculpt-performance.md) are recorded separately.
