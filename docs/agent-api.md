# Pentimento agent API v1

The [Python example](../tests/agent/workflow.py) needs only the standard library.
It creates a disposable directory, starts two independent processes, and compares
their results.

An installed copy includes the executable and the examples. From the folder
containing this guide, try the command for your operating system.

| Platform | Command |
| --- | --- |
| Linux | `python3 -B ../tests/agent/workflow.py /usr/bin/pentimento-agent` |
| Apple silicon | `python3 -B ../tests/agent/workflow.py ../../MacOS/pentimento-agent` |
| Windows | `py -3 -B ../tests/agent/workflow.py ../pentimento-agent.exe` |

For a source checkout, run the following in the workspace root with the
Rust toolchain used by the editor. On Windows use the executable ending in `.exe`.

```sh
cargo build --locked -p pentimento-scene --features agent --bin pentimento-agent
python3 -B tests/agent/acceptance.py target/debug/pentimento-agent
target/debug/pentimento-agent --version
target/debug/pentimento-agent --schema request
target/debug/pentimento-agent <<'END'
{"version":1,"request_id":"tools","command":{"op":"describe"}}
{"version":1,"request_id":"plan","expected_revision":"0","command":{"op":"edit","dry_run":true,"edits":[{"op":"add","kind":"Sphere","name":"Study","position":[0,0,0]}]}}
{"version":1,"request_id":"commit","expected_revision":"0","command":{"op":"edit","edits":[{"op":"add","kind":"Sphere","name":"Study","position":[0,0,0]}]}}
{"version":1,"request_id":"state","command":{"op":"inspect"}}
END
```

The [acceptance runner](../tests/agent/acceptance.py) invokes the independent
clients against one executable. Run an individual client with the same binary
argument while developing. For a separate Rust application, start with the
[SDK guide](rust-sdk.md) and [consumer](../examples/rust-agent/).

## Discover the contract

Start with `describe`. It lists commands, edits, modeling tools, brush presets,
device requirements and the operations that accept cancellation. Read `inspect`
before making choices that depend on project settings. Use `material_nodes` for
the available graph inputs, ranges, outputs and masks.

For machine-readable details, use `--schema` with `request`, `response`,
`progress` or `cancellation`. The default is `request`. A running session
accepts the same query. The result's `schema` is a self-contained JSON Schema
2020-12 document. Rust callers use `SchemaKind::Request.document()`.

```json
{"version":1,"request_id":"input","command":{"op":"schema","subject":"request"}}
```

A schema validates the shape of a request. A dry run also checks it against
the current scene and available resources. Plan and commit against the same
revision. A dry run consumes no IDs and writes no files.

## Calling from Rust

Enable the `agent` feature of `pentimento-scene`. The native session runs on the
calling thread, with no display, GPU or window loop. It uses the scene crate's mesh,
material and image types internally. Its public operations take ordinary Rust data.

```rust
use pentimento_scene::agent::{Command, Edit, PrimitiveType, Session};
let mut editor = Session::default();
let add = Edit::Add {
    kind: PrimitiveType::Cube, name: "Block".into(), position: [0.; 3],
};
let batch = Command::Edit { edits: vec![add], dry_run: false };
editor.execute(Some("0"), batch, |done, total| {
    eprintln!("{done}/{total}");
    true
}).expect("add a block");
assert_eq!(editor.inspect().objects[0].id, "1");
```

Use `Session::execute_report` with the same arguments for the outcome and a
change summary. `Session::request` and `Session::request_json` take complete
versioned messages. Progress-aware variants take a callback that can stop work.

## Protocol and recovery

One local process owns one session. Send one UTF-8 JSON request per line and
read one flushed reply. Exiting discards the in-memory session. Treat the process
as a local file-capable tool and restrict access to its input accordingly.

Every reply has `version`, `request_id`, `revision`, `unsaved`, `can_undo`,
`can_redo` and `result`. The result is either `{"Ok":{"kind":"scene",...}}`
or a failure with a stable `code`, explanatory `message`, optional `edit_index`,
a `recovery` action and any conflicting paths.
An invalid command keeps the request ID when its envelope can be decoded.
Malformed JSON has an empty request ID. An edit index is zero-based or
null. Request IDs correlate responses. They do not deduplicate retries.

The revision starts at decimal string `"0"`. It advances on committed edits,
undo, redo, history clearing and project replacement. Supply `expected_revision`
to reject stale commands. Inspect after a conflict or lost response before
replanning. Object IDs are decimal strings scoped to one project. Retain the
revision with IDs. A new edit after undo allocates fresh object IDs in the
session. Opening a different project changes the scope of every ID.
The scene result includes object transforms, material color in linear RGBA,
visibility, sculpt and paint state, the camera, sky, lighting and render profile.
The numeric `lights` count remains available alongside `lighting.sources`.

A successful edit, dry run, undo, redo or project replacement reports `changes`.
Object and light groups each have `added`, `updated` and `removed` IDs.
Refresh all updated records, even if they happen to look the same. The
`camera`, `look` and `projection` flags track the corresponding scene settings.
The object list covers changed mesh, canvas and paint data. If
`project_replaced` is true, discard every cached ID and rebuild from the
returned scene. A plan describes proposed changes. Failures have no change
summary.

| Recovery | Next action |
| --- | --- |
| `correct_request`, `use_supported_version` | Check the schema or protocol version before sending another request. |
| `inspect_and_replan`, `inspect_history` | Read the latest scene, revision and undo state. |
| `save_before_replacing` | Save first or explicitly choose to discard the work. |
| `revise_batch` | Correct the failing edit and resubmit the whole batch. |
| `retry_at_revision` | Acknowledged cancellation preserved the previous revision. |
| `review_destinations`, `check_files` | Check every path and any retained recovery files before approving replacement or retrying. |

| Command | Fields and behavior |
| --- | --- |
| `describe`, `inspect` | Available commands, edits and project version, or current scene |
| `schema` | Select the message type with `subject`. |
| `polygons`, `sculpt_surface` | Use an object `id` to read topology or the displayed sculpt surface, masks and UVs. |
| `sample_skin` | Supply `id` and an array of vertex `indices` to read bind and posed positions and positive joint influences. |
| `preview_weights` | Supply `id` and a spherical `brush` to [measure the transfer before editing](#editing-skin-weights). |
| `sample_animation` | Supply `id` and a `cursor` or null to [read joint transforms and shape weights](#rigging-and-animation). |
| `sample_texture` | Read an original `slot` on mesh `id` at top-left `uv0`. Returns bilinear straight linear RGBA, before tint, vertex color or paint. For color slots, choose `output_space` from `rec709` (default), `acescg` and `aces2065-1`. |
| `sample_canvas`, `sample_paint` | Supply `id` and `uv`. For a canvas, optional `layer` reads that layer alone. |
| `probe` | Supply a world `position` for six directional diffuse light measurements. |
| `raycast` | Send world `rays` to find the closest visible triangle, object ID, normals, UVs and brush sample per ray. Optional `id` restricts the search. |
| `geometry` | Supply `id` for the current local triangle mesh, bind positions and rig. Sculpt surfaces give the displayed level. |
| `material_nodes` | The shared graph catalog with input types, ranges, defaults and outputs |
| `edit` | Nonempty `edits` array, optional `dry_run` defaults to false. One batch forms one history step. Dry runs return a planned scene. |
| `undo`, `redo`, `clear_history` | History stays in memory. Clear it to release retained snapshots. |
| `new`, `open` | Set `discard_unsaved` to true to explicitly discard changes. Open requires `path`. |
| `save` | Absolute `path` to a new project or the session's unchanged file. Save to a new name after an external edit. |
| `checkpoint` | Write an independent recovery project at `path`. Preserve the current save destination and unsaved state. |
| `recover` | Restore a checkpoint from `path` as unsaved work. The discard guard applies. Save the recovered work under a new name. |
| `export_objects` | As for `export`, with optional `ids` in output order, including hidden meshes, or omit for all visible meshes. Set `own_geometry` to true to skip painted displacement while retaining animation. |
| `export_images` | Supply `id` and an existing absolute `folder` for a canvas or a painted object's maps. For a linear float EXR color map supply `output_space` as `rec709`, `acescg` or `aces2065-1`. The default color format is sRGB PNG. Data maps remain PNG. The optional `replace` list authorizes exact paths. |
| `export` | Absolute GLB or OBJ `path`. Supply the exact existing paths authorized for replacement in `replace`, including MTL and texture files. Defaults to none. |
| `render` | Absolute PNG or EXR `path` and optional independent preview `settings` below. |
| `render_project` | Absolute PNG or EXR `path`. Trace the saved camera using the project profile. |
| `render_animation` | Numbered PNG or EXR frames from the saved camera. Choose [clips, timing, quality and destination](#render-an-animation). |
| `render_viewport` | Use the [offscreen GPU renderer](#offscreen-viewport) with an absolute `path`. |

A successful write returns `path` and the full list of `files`. A replacement
conflict on export or render returns `file_error` with a `conflicts` array.
Review those paths before retrying with `replace`. For a still, use an array
with the exact absolute output path, for example
`"replace":["/tmp/study.png"]`. The default is an empty array. In Rust,
supply `replace: vec![]` to keep existing files. Approval covers existing destinations
only. A concurrent change after the export starts aborts publication. Retrying
the same export after interruption lets the engine repair its earlier changes.
Keep the recovery directory if the error identifies a changed destination.

## Object and mesh edits

Use metres, positive Y up, XYZW quaternions and RGB components in [0, 1].
Use the following edit fields with the corresponding `op`.

- `add` takes `kind` (Cube, Sphere, Cylinder, Plane, Torus, Cone or Capsule),
  `name` and world `position`. Use `move` with `id` and world `position`.
- `mesh` takes `name`, world `position` and `mesh`. Its `positions` are local
  XYZ triples. Supply counterclockwise `indices`, or omit them for consecutive
  triangles. Optional `uv0`, `uv1`, `normals`, `tangents` and linear RGBA
  `colors` have one value per vertex. The engine generates omitted normals.
- `model` takes `id`, `element` (`Vertex`, `Edge` or `Face`), optional `indices`
  and a `tool` such as `{"Inset":{"width":0.1,"depth":0.02,"each":false}}`.
  Read indices from `polygons` and refresh them after topology changes.
  Omit the indices to operate on the whole element class. See the
  [modeling client](../tests/agent/modeling.py).
- `vertex_colors` takes `id` and `colors` in the order returned by `geometry`.
  Use null to remove the colors.
- `duplicate` takes `id`, `name` and world `position`. It preserves paint and
  allocates fresh identities. Set `triangles` to true to make a riggable copy
  of the current sculpt level, polygon mesh or animated pose.
- `editable_copy` takes the same `id`, `name` and world `position`. It freezes
  the current pose or level into triangles for topology editing, keeps UV0,
  omits UV1 and bakes vertex colors into the base texture under the paint
  layers. Existing paint keeps its dimensions. For unpainted meshes you can
  set the bake `size` in texels. By default it uses the original color image
  size or 1024 × 1024 for a bare mesh. An overlapping texture can need more
  room when its islands are separated. Use this command before modeling or
  sculpting if `has_vertex_colors` or `has_uv1` is true. The source retains
  its original attributes. The editor provides **Edit → Make editable copy**.
- `transform` takes `id`, `position`, unit `rotation_xyzw` and nonzero XYZ
  `scale`. Use `rename` with `name`, `visibility` with `visible` or `delete`
  with just the object `id`. A new name must contain a non-whitespace
  character and cannot contain NUL. Names can repeat. Use IDs for edits.
- `camera` takes a `camera` object with world `target`, `distance` in metres
  and orbit `yaw` and `pitch` in radians. Inspect returns the current camera.
- `material` takes `id`, `srgb`, `roughness` and `metallic` for a plain material.
- `finish` takes `id` and the full `settings` from the object's `material`.
  This includes sRGB `color` and `emissive` triples, `emissive_strength`
  from 0 to 1000, `double_sided`, and unit values for `opacity`, `metallic`,
  `roughness`, `reflectance`, `clearcoat` and `clearcoat_roughness`. The optional
  `optics` hold what traced pictures show: `stretch` (0 to 1) and
  `stretch_angle` in degrees for brushed metal, a thin `film` in nanometres
  with its `film_ior`, and `ior` and `dispersion` (0 to 2) of glass. Change
  color, roughness, metalness and reflectance in the graph when one is attached.
- `material_display` takes the object's `material_display` as `settings`,
  plus its `id`. This sets the alpha mode, culling, depth bias, unlit and fog
  flags. For example `"alpha":{"Mask":0.5}` selects a cutoff of one half.
- `texture` takes `id`, `slot`, absolute image `path` or null to remove it,
  and optional `repeat` (default false). The `base_color` and `emissive` maps
  honor embedded profiles. Use [`source_space`](https://github.com/MrScripty/Pentimento/blob/main/docs/color-management.md#check-or-override-a-texture)
  to override an image encoding, for example `display-p3` or `acescg`. `metallic_roughness` stores roughness in green and metalness in
  blue. `normal` uses tangent space and `occlusion` uses the red channel.
  These three data maps store linear values. Inspect `textures` for dimensions,
  `bits_per_channel`, `srgb` and repeat behavior. The base color image must match existing paint dimensions.
  The [material client](../tests/agent/materials.py) embeds all five maps,
  removes the sources and checks their samples after export and reimport.
- `surface` takes `id` and a uniform material `graph`. A null graph detaches the
  nodes while retaining base channels. Inspect returns each object's `material_graph`.
  Patterned graphs require a painted layer.
- `point_light` takes world `position`, `srgb` and `lumens`.
- `light` accepts a `light` object with `name`, world `position`, optional unit
  `rotation_xyzw` and `settings`. Start from one of the four `light_defaults`
  in `describe`. The local −Z axis points into the scene. The area rectangle
  lies in XY. Sizes and radii are metres, the spot cone is the full angle in
  degrees and intensity is lumens, or lux for a directional light. Omit the
  numeric `id` to create a light. To edit it, copy its `id` and `light` from
  `lighting.sources`. Supply a top-level absolute `picture` path to replace
  the embedded slide. Omission retains the existing slide. `delete_light`
  takes the numeric `id`. IDs are scoped to the project.
- `surroundings` takes `settings` and an optional absolute `panorama` path
  to an HDR or EXR image. Supply a 2:1 panorama for `Image`. The other choices
  are `Sky`, `ThreePoint`, `SoftBox` and `Rim`. The project embeds both kinds
  of image. [The lighting example](../tests/agent/lighting.py) removes both
  originals, restarts the editor and compares the pictures.
- `view`, `sky` and `medium` take `settings` from the corresponding
  `lighting.view`, `sky` and `lighting.medium` inspection fields. A null
  medium clears fog or water. Exposure is EV100 and aperture is an f-number.
  `shutter` holds the seconds that it stays open, up to 10. Path-traced pictures
  then blur what a posed clip moves during that time.
- `ambient_occlusion` takes preview `settings` with `enabled`, `quality_level`
  from 0 to 3 and `constant_object_thickness` from 0.0625 to 4 metres.
- `bounce` takes `settings` like the `bounce` inspection field. The default
  is disabled, resolution 16, 64 rays, strength 1 and seed 1. Use `probe`
  for radiance in the order +X, −X, +Y, −Y, +Z, −Z and the `inside` flag.
  The path tracer samples successive interactions independently.
- `render_profile` accepts `settings` like the `render` inspection field.
  The complete profile, camera and view are editable and undoable.
- `sculpt` takes `id`, object-local `center` and `normal`, `radius` in metres
  and `strength` in [0, 1]. It applies an inflate stroke.
- `sculpt_tools` takes `id` and ordered `edits`. Choose a brush from
  `describe.sculpt_brushes` and send local position, normal, pressure and
  time samples. The [sculpt client](../tests/agent/sculpting.py) demonstrates
  masking, subdivision, levels, remeshing, reduction and quad reconstruction.
  Reducing keeps the texture layout. The other rebuilds make a new one and move
  paint into it.
- `paint` takes `id`, bottom-left `uv`, `radius` in texels, linear `rgba` and
  square DirectUV atlas `size`. Match the size on subsequent dabs.
- `import` takes an absolute `path` to GLB, glTF, OBJ, STL or PLY and
  frames the new objects. Use `import_at_source` with the same `path` to
  preserve file coordinates, dimensions and the current camera when assembling
  a scene from separate files. Each imported part has its own 32-bit vertex
  and triangle-corner indices. The memory check covers all the parts together.
  OBJ and PLY faces can be concave, including faces with thousands of corners.
  PLY list lengths and vertex indices must use integer types and integer tokens
  in ASCII files. The [modeling example](../tests/agent/modeling.py) reopens
  the result after removing its sources and checks the triangulated geometry.

## Paint layers and projection

For a fresh mesh, check `has_uv0` before planning strokes. Use
`prepare_paint` with an object `id` and `size` in texels, e.g. `[1024,512]`,
to separate overlapping faces and transfer the underlying textures. This can
split vertices. Fetch `geometry` or repeat `raycast` afterwards. Supplying a
size on the first layer edit or canvas projection generates missing UVs
automatically and keeps existing UV addresses. The [layout client](../tests/agent/layout.py)
checks editable polygons, sculpt levels, skin weights, shape keys and colors.

Use `layers` with an object `id`, `size` in texels for a new atlas and an array
of `edits`. A fresh stack starts at layer 0. Inspect `layers.stack` from bottom
to top for stable layer IDs, individual properties, masks and live recipes.
The [layer client](../tests/agent/layers.py) paints a material, adds a
procedural finish, edits its mask and bakes it. `resize_paint` takes `id` and
`size`, the longest side in texels. It preserves the aspect ratio to whole
pixels, resizes all map channels and keeps live recipes editable. Undo restores
the original pixel data.

Use `painted_height` with `id` and `settings` to show height as `Relief`
(the default), `Displaced` or `Hidden` in the `view` field. The multiplier
`amount` ranges from −10 to 10 and defaults to 1. Set `finer` to use more
triangles on the displayed surface. Use `bake_height` to commit the result
to the mesh. Optional `splits` gives the number of subdivisions before baking
(default 0). By default the bake clears visible height. Set `keep_height`
to true to retain the channels and hide them. The [height client](../tests/agent/height.py)
checks GLB output and undo.

A `canvas` is a separate editable object in front of the current camera. Its
width and height are texel counts. Distance defaults to 2 metres. The initial
layer is transparent. The following requests work in a new session.

```json
{"version":1,"request_id":"poster","command":{"op":"edit","edits":[{"op":"canvas","name":"Poster","size":[256,128]},{"op":"paint_canvas","id":"1","edits":[{"op":"create","name":"Stripe"},{"op":"stroke","stroke":{"samples":[{"uv":[0.1,0.5]},{"uv":[0.9,0.5]}],"radius":8,"rgba":[1,0,0,1]}}]}]}}
{"version":1,"request_id":"pixel","command":{"op":"sample_canvas","id":"1","uv":[0.5,0.5]}}
```

Both stroke tools take bottom-left normalized UVs, straight linear RGBA and
a radius in texels. Pressure controls deposition. A clone stroke also needs
its source UV. Object layers can additionally carry roughness, metalness,
signed height in local metres and masks. Samples return top-left texel
indices and premultiplied linear RGBA. The material pairs in `sample_paint`
hold a premultiplied value and coverage.

### Painting on the surface

Use `raycast` to aim without a window. Each ray has a world `origin`, a
nonzero `direction` and optionally an exclusive `max_distance` in metres.
The engine normalizes the direction. The nearest hit on the current
authoring triangles is returned per ray, in order, with `null` for a miss.
Use `sides` of `Front`, `Back` or `Both` (default). Hidden objects participate
only with `include_hidden` enabled. Re-query after geometry or pose edits.

A hit includes the three vertex indices in `vertices`, in the same order as
the barycentric coordinates. Pass them to `sample_skin` to find the original
bind positions on an animated mesh.

A hit's `sample` can go directly into a layer `surface_stroke`. Use
`local_position` and `local_normal` to sculpt there. The original mesh `uv0`
has its first row at V = 0. The converted `paint_uv` feeds `sample_paint`
and is null outside the atlas or without UVs. Normals are geometric face
normals. Ray queries use the editable mesh before preview displacement.

For a self-contained example, run
`python3 -B tests/agent/surface_paint.py target/debug/pentimento-agent`.
It picks a panel through an occluder, crosses two texture islands and
checks that the reopened project exports the same GLB. The core edit is
shown below. Use triangle numbers from `geometry` (zero-based) and three
non-negative corner weights summing to one, or reuse the returned samples.

```json
{"op":"layers","id":"1","size":[100,100],"edits":[{"op":"surface_stroke","stroke":{"samples":[{"face":1,"barycentric":[0.5,0.2,0.3]},{"face":2,"barycentric":[0.2,0.3,0.5]}],"radius":0.12,"rgba":[1,0,0,1],"channels":{"roughness":0.2,"height":0.012}}}]}
```

Surface strokes use world metres for radius and signed height. Pressure
runs from zero at `min_radius` to one at `radius`. Tip `axis` is a world
direction and `symmetry` mirrors across local X, Y and Z planes. Use
`describe.surface_stroke_defaults` for the complete settings. `seed` fixes
the tip variation, including scatter, grain and jitter. A clone stroke
requires a `source` triangle sample. A mask accepts only color. Paint black
to hide a region and erase to restore it.

The same layer batch accepts the following operations.

- `fill` takes straight linear `rgba`, optional `blend`, `channels` and
  `region`. Region kinds are `layer` (default), `object`, `part`, `island`,
  `flat_side`, `similar` and `mask`. Connected regions take an `at` sample.
  For `similar`, supply `tolerance` in [0, 1] and optional `sample_all`.
- `gradient` takes world `from` and `to` points, two RGBA `colors` and
  optional `radial`, `blend` and `channels`. Use `channels.color` set to
  false to lay only roughness, metallic or height. Set `level` to bring
  existing relief to the given height.
- `mask_surface` and a mask fill region take a `mask` with kind `Edges`,
  `Cavities`, `Top`, `Height` or `Noise`. Size is in metres. Amount,
  contrast and breakup run from zero to one.
- `height` takes an `edit` of kind `from_color` with `height` in world
  metres, `scale` with `factor`, `smooth` with `radius` in texels, `clear`
  or `from_sculpt`. Show a lower sculpt level to bake finer detail.
- `filter` takes the same `filter` as a canvas layer. `clear` removes the
  active layer's paint channels, or restores its mask to full coverage.

### Projecting a canvas

Use `project_canvas` with the canvas `id` and a `receivers` array. Each
receiver has its own object `id`, optional `layer` and a `size` pair when
creating its atlas. Visible objects outside the list still block light from
the canvas eye. If any receiver gets no paint, the entire edit fails.
Projected marks remain editable after deleting the source canvas.
`clear_projection` removes a saved live projection from the canvas with
this `id`, optionally restricted to one `receiver`. It leaves committed UV
layers intact. The [canvas client](../tests/agent/canvas.py) checks occlusion,
rollback, further edits and identical exports across a restart.

`export_images` writes the visible canvas composite or the object's color
and available roughness, metalness, normal and height maps. The last two use
16-bit samples. The height PNG carries the surface midpoint and scale in its
description. Color defaults to sRGB PNG. To preserve HDR and extended RGB,
set `output_space` to `rec709`, `acescg` or `aces2065-1` for a 32-bit float EXR
with premultiplied alpha. Value maps use linear PNG samples. The set is
published together. If any destination needs approval, review every path in
`conflicts` before sending a new `replace` list.

## Progress and cancellation

The Rust callback reports completed and total edits, scanlines, ray tests or rendering stages. Returning
false at a progress boundary cancels before publication. A failed batch leaves
the session unchanged. A file error warrants inspecting the destination before
retrying, especially after an interrupted multi-file write.

Start `pentimento-agent --stream` to receive progress events on stdout between
the request and its final reply. Keep one cancellable request outstanding.
An event looks like this.

```json
{"version":1,"request_id":"frame","event":"progress","unit":"scanlines","completed":16,"total":512}
```

Send `{"version":1,"cancel":"frame"}` on stdin to ask for cancellation at the
next boundary. Reuse the request ID from the event. This control line has no
separate reply. A late cancellation has no effect. Only the final response
with `result` establishes success or failure, even after 100% progress. The
[stream client](../tests/agent/stream.py) also checks that a cancelled render
leaves no files behind.

## Rigging and animation

See the [animation client](../tests/agent/animation.py) for both individual
edits and complete rig replacement. An `animate` operation takes `id` and an
`edit` with one of these operations.

| Operation | Arguments |
| --- | --- |
| `joint` | `name`, bind-space `position`, positive `radius`. Omit `parent` for the root. A child takes influence from its parent with a smooth falloff. |
| `transfer_weights` | `source` and `destination` joint indices, `amount` and a [vertex or sphere region](#editing-skin-weights) |
| `shape` | `name`, local `center`, `radius` and XYZ `offset` |
| `key` | `clip`, `seconds`, `target`, numeric `values` and optional `interpolation` for a new curve |
| `set_interpolation` | `clip`, `target` and `interpolation` for an existing curve |
| `set_tangents` | `clip`, `target`, exact key time `seconds` and the `incoming` and `outgoing` derivative vectors |
| `smooth_curve` | `clip` and `target` for a translation, scale or shape weight curve |
| `delete_key` | `clip`, `seconds` and optional `target` to restrict the deletion to one curve |
| `move_key`, `copy_key` | `clip`, `seconds`, `to_seconds` and optional `target` |
| `retime_clip` | `clip` and a new positive `duration` in seconds |
| `copy_clip` | `clip` and a unique `name` for the independent copy |
| `rename_clip`, `remove_clip` | `clip` and, for renaming, the new `name` |
| `freeze` | Preserve the displayed mesh and detach its rig |

Keys target a zero-based bone with a `property` of `translation`, `rotation`
or `scale`. The `weights` property targets all the shapes in order. Times
are nonnegative seconds. Interpolation can be `step`, `linear` (default) or
`cubic_spline`. Transforms are relative to the parent. Shape deltas apply in
bind space before linear blend skinning.

Changing to cubic starts with flat tangents. The engine chooses equivalent
signs for successive unit quaternions to keep the short rotation. Switching
away from cubic discards both tangents. Undo restores them. Each derivative
has the same number of components as a value, in units per second. For
example, translation uses three metres-per-second components. `smooth_curve`
makes a cubic curve with flat endpoints. For each component it sets both
slopes to zero at turns and uses the harmonic mean of the two adjacent
speeds elsewhere. For rotations, edit the four XYZW derivatives explicitly.

For a time edit use the exact time from the track's `times` array in
`geometry`. Omitting `target` affects every channel keyed at that time.
Move and copy take the entire key, including any cubic tangents, and move
the playhead to the destination. If even one affected channel has a key at
the destination, the whole edit is rejected. Pick another time or select a
single channel. Use `key` to replace a value intentionally.

Copy a clip before trying a different pace. The copy becomes current and
holds the source pose if the source was playing. Retiming scales times from
zero to the last key, including the current playhead for that clip. It scales
the cubic derivatives inversely, preserving the motion at the same fraction
of the clip. A clip with only keys at zero needs a later key first.

```json
{"version":1,"request_id":"bounce","command":{"op":"edit","edits":[{"op":"animate","id":"1","edit":{"op":"joint","name":"Root","position":[0,0,0],"radius":1}},{"op":"animate","id":"1","edit":{"op":"key","clip":"Lift","seconds":0,"target":{"property":"translation","bone":0},"values":[0,0,0]}},{"op":"animate","id":"1","edit":{"op":"key","clip":"Lift","seconds":1,"target":{"property":"translation","bone":0},"values":[0,1,0]}},{"op":"pose","id":"1","cursor":{"clip":"Lift","seconds":0.5}}]}}
```

To inspect the motion without changing the document or loading vertex data,
check the `rig` counts and `clips` in `inspect`, then sample a time on a clip.
A null `cursor` samples the rest pose. Omit `include_tracks` for just the
sample. Set it to true to also retrieve all channel times, interpolation
and packed key values for the chosen clip.

```json
{"version":1,"request_id":"halfway","command":{"op":"sample_animation","id":"1","cursor":{"clip":"Lift","seconds":0.5},"include_tracks":true}}
```

The joint array follows the rig order. Each entry includes its name, parent
index, parent-relative `local` pose and two column-major matrices,
`object_from_joint` and `world_from_joint`. Indices 12 through 14 are the joint
position in metres. The matrices map joint coordinates into the indicated
space before any inverse bind transform. The shapes array pairs each shape
name with its sampled weight.

Use `pose` with a null `cursor` for the rest pose. The `rig` edit takes the
entire `rig` returned by `geometry`, or null to freeze the current pose.
Sculpting and operations that replace the topology require a detached mesh.
Use GLB for animation interchange. Its nodes and weights hold the rest pose,
wherever the cursor stands. OBJ exports the displayed geometry.
Live recipes are evaluated on the rest pose, so a pose never moves a pattern
over the surface. Bake a layer before freezing a pose to keep its pattern.

### Editing skin weights

Use zero-based joint and mesh vertex indices. If you started with the Lift
example on a unit cube, add a child and check the effect of a spherical
brush before moving half the remaining root influence.

```json
{"version":1,"request_id":"child","command":{"op":"edit","edits":[{"op":"animate","id":"1","edit":{"op":"joint","parent":0,"name":"Tip","position":[0,0.5,0],"radius":1.5}}]}}
{"version":1,"request_id":"measure","command":{"op":"preview_weights","id":"1","brush":{"source":0,"destination":1,"amount":0.5,"center":[0,0.5,0],"radius":1,"hardness":0.8}}}
{"version":1,"request_id":"move","command":{"op":"edit","edits":[{"op":"animate","id":"1","edit":{"op":"transfer_weights","source":0,"destination":1,"amount":0.5,"region":{"kind":"sphere","center":[0,0.5,0],"radius":1,"hardness":0.8}}}]}}
```

The preview reports the total `vertices`, the number `affected` and the
`mean_transfer` and `max_transfer` over the affected vertices. Each transfer
is a fraction of the vertex's total weight. If none would change, the
statistics are zero and a submitted edit will be rejected.

- `amount` is a fraction of the **source joint's** weight, above 0 and at
  most 1. The other joints keep their influences. The same weights apply
  to every clip. Undo restores the previous binding.
- `center` and positive `radius` are in bind-space metres. `hardness` is
  the fraction of the radius with full effect. It defaults to 0 for a
  smooth falloff. At 1 every point strictly inside has full effect.
- For an exact selection, replace the sphere with
  `{"kind":"vertices","indices":[0,1,2]}`. List each vertex once. A
  sphere can cover several vertices at the same position along a seam.
  Inspect individual results with `sample_skin`, supplying `id` and
  `indices`. The returned `vertices` follow request order and give both
  `bind` and displayed `position` in object-local metres.

## Render an animation

After creating the Lift clip above, choose a writable absolute prefix. This
request samples one second at 24 fps, including both endpoints.

```json
{"version":1,"request_id":"frames","command":{"op":"render_animation","path":"/tmp/lift.png","targets":[{"id":"1","clip":"Lift"}],"range":{"fps":24,"frames":25},"profile":{"width":320,"height":240,"samples":2,"bounces":2,"seed":7,"transparent":true}}}
```

- List each object once in `targets`. Each clip plays on the same clock.
  Unlisted objects hold their current pose. Use `[]` to animate only moving
  light patterns. The operation leaves the project, cursor and history intact.
- Frame one samples `range.start_seconds` (default zero). Each following
  sample advances by `1 / fps` seconds. Rates may be fractional, for example
  23.976. Use a nonnegative start time, a positive rate and a positive integer
  frame count. Curves hold their nearest endpoint outside the keyed interval.
- Omit `profile` to use the saved project profile. An explicit profile uses
  the standard defaults for missing fields. The CPU path tracer handles
  every frame, including projects that use the viewport for still pictures.
- The example writes `lift-000001.png` through `lift-000025.png`. The prefix
  itself stays untouched. Numbering uses at least six digits, extending to
  fit the entire range. Choose `.exr` for linear light. The response names
  the first output in `path` and lists all frames in `files`, in order.
- Review `conflicts` before retrying with the exact paths in `replace`.
  The exporter checks destinations before rendering, stages the complete
  sequence beside them and checks again during publication. Allow disk
  space for the entire new set. Progress counts scanlines across all frames.
  [Cancellation](#progress-and-cancellation) before publication discards
  staged frames. Wait for the final response before consuming the files.

The [animation example](../tests/agent/animation.py) compares each frame
with an independent pose and still render after a restart.

## Editable glass

After adding a sphere with ID 1, send this as a single line. Substitute
`ClearCoatSurface`, `GlowSurface` or `VelvetSurface` to try the other finishes.
Graph colors are linear. The example uses the same node and link representation
as the editor. Use `material_nodes` to discover the available controls.

```json
{"version":1,"request_id":"glass","command":{"op":"edit","edits":[{"op":"surface","id":"1","graph":{"nodes":[{"id":1,"kind":"Material"},{"id":2,"kind":"GlassSurface","values":{"color":[0.8,0.95,1.0],"amount":0.95}}],"links":[{"from":2,"output":"surface","to":1,"input":"surface"}]}}]}}
```

The CPU renderer uses the material index of refraction for glass. Glow emits up
to four times the base color, whatever the exposure is. Set
at least two bounces to see paths through a closed glass object, and one for
surfaces to reflect their surroundings. [What the path tracer
follows](https://github.com/MrScripty/Pentimento/blob/main/docs/getting-started.md#what-the-path-tracer-follows) covers reflections,
skin, leaves, haze and canvases. These four
finishes and their painted masks export as glTF material extensions. The
viewport estimates glass thickness from the opposing face and samples the
visible image. Keep objects in frame or use the path tracer for offscreen
light paths. The [surface study](../tests/agent/finishes.py) checks both
the rendered masks and the magnification of a stripe through a sphere. The [glTF material extensions](https://github.com/KhronosGroup/glTF/tree/main/extensions/2.0/Khronos)
describe how transmission, clearcoat, emissive strength and sheen travel
between applications. Keep the project to retain the editable graph.

## Offscreen viewport

`render_viewport` uses the desktop renderer and the project's camera. Supply
an absolute path to a new PNG or EXR file. Each omitted dimension and the
background setting come from the saved render profile. An override affects
only that output. It preserves the saved renderer, undo stack and revision.

```json
{"version":1,"request_id":"proof","command":{"op":"render_viewport","path":"/tmp/proof.png","width":640,"height":360,"transparent":true}}
```

The `gpu_commands` field of `describe` identifies commands that need a
graphics adapter. A software Vulkan adapter also works. No command needs a
display. On `renderer_unavailable`, check the device and requested size or
use `render_project` to produce a CPU render. `stages` progress counts scene
preparation, device creation, camera setup and completed readback. Stage 3
can repeat while the renderer waits for lights and materials. Cancellation
is accepted through stage 4 before the destination is published.

The optional [viewport test](../tests/agent/viewport.py) uses Pillow. It
checks cancellation, the saved camera, output overrides, PNG alpha and EXR,
and then compares CPU output against the original. The portable acceptance
suite requires neither Pillow nor a graphics adapter.

## CPU render settings

Use `render_project` to reproduce the project camera. The following requests
set a persistent profile and then save a picture. Choose a new output name
that is absolute on the host machine.

```json
{"version":1,"request_id":"quality","command":{"op":"edit","edits":[{"op":"render_profile","settings":{"renderer":"PathTracer","width":640,"height":360,"samples":16,"bounces":4,"seed":11,"transparent":true}}]}}
{"version":1,"request_id":"picture","command":{"op":"render_project","path":"/tmp/study.png"}}
```

The profile defaults to `Viewport`, 1920 × 1080, eight samples, three bounces,
seed 1, `denoise` on and an opaque background. All editors offer both renderers: egui
on its [Render page](https://github.com/MrScripty/Pentimento/blob/main/docs/render-page.md), the others under **Present**. The agent commands `render`, `render_project` and
`render_animation` always use the CPU path tracer. The [camera example](../tests/agent/rendering.py)
exercises fresh-process rendering, depth of field, exposure, alpha and EXR.
For GPU tracing, MaterialX overrides and additional EXR passes, save
the project and use the [native render command](https://github.com/MrScripty/Pentimento/blob/main/docs/renderer.md).
For repeated shots use `pentimento-render PROJECT --serve` or load an
inline mesh with `pentimento-render-agent`. The separate [render protocol](https://github.com/MrScripty/Pentimento/blob/main/docs/render-agent.md)
returns image bytes or linear pixel statistics. Saved projects default to
[ACEScg transport](https://github.com/MrScripty/Pentimento/blob/main/docs/color-management.md). Inline scenes default to linear Rec.709.

For a quick preview from another angle, `render` takes these independent
`settings`. Each field defaults separately.

```json
{"width":512,"height":512,"eye":[1.4,1,2],"target":[0,0,0],"vertical_fov":38,"samples":8,"bounces":3,"seed":1,"exposure":1,"transparent":false,"denoise":true,"seconds":0}
```

Eye and target use world metres. Vertical field of view is in degrees.
For this preview, exposure is a linear multiplier, the lens is a pinhole,
environment brightness is relative and `seconds` sets the phase of moving
light patterns. `denoise` takes out the noise of few paths by averaging light over
parts of the same surface, in PNG and EXR alike. Set it to false for the plain
result of the paths. `render_project` uses the camera's EV100 exposure, lens,
tone curve, focus and bloom. PNG stores straight-alpha sRGB. EXR stores
premultiplied scene-linear half floats before the exposure and tone curve.

Zero bounces includes direct lighting. Further interactions sample diffuse
light, reflections and transmission. Materials include base color, vertex
colors, metallic and roughness maps, normal maps, occlusion, alpha and emission.
Lights can use temperature, soft shadows, slides and caustics. An invisible
background still illuminates and reflects in objects. Water and fog use
single scattering along the camera ray, also behind mirrors and glass. Particle detail and shafts differ
from real-time rendering. AgX and Filmic use analytic approximations on CPU.
