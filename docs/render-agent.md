# Headless render agent v1

A local worker holds one prepared scene between shots. Reuse the geometry, acceleration structures, compiled materials and GPU device by sending small render requests over the same pipes. Each image starts a fresh sample sequence. The worker runs on native hosts without an editor, network connection or output directory.

These commands were tested with Rust 1.99.1. Use `cargo +1.99.1` if your default toolchain is older. From the repository root, build and run the [Python example](../examples/rendering/agent.py). It loads a triangle once, measures the mean ACEScg color and decodes two PNGs in memory.

```sh
cargo build --locked --release -p pentimento-renderer --bin pentimento-render-agent
python3 examples/rendering/agent.py
```

For a CPU-only build add `--no-default-features`. To use a saved camera, lights and painted assets, launch the [project renderer](renderer.md) with `--serve`. It opens the caller-selected project and assets at startup. The same Python example detects the prepared project and skips the inline load.

```sh
cargo build --locked --release -p pentimento-scene --features agent --bin pentimento-render
python3 examples/rendering/agent.py target/release/pentimento-render examples/rendering/studio.pentimento --serve
```

## Exchange

Start the executable once. Send a UTF-8 JSON object followed by LF on stdin, flush, then read one JSON line on stdout. The worker processes requests in order and flushes each reply. Read replies promptly to avoid blocking the pipe on a large image. Close stdin to stop the worker. Commands cannot open paths, write files or fetch resources.

```jsonl
{"version":1,"request_id":"hello","command":{"op":"describe"}}
{"version":1,"request_id":"scene","command":{"op":"load","scene":{"materials":[{"base_color":[0.8,0.2,0.04,1]}],"meshes":[{"id":7,"positions":[[-1,-1,0],[1,-1,0],[0,1,0]],"indices":[0,1,2]}]}}}
{"version":1,"request_id":"check","command":{"op":"render","format":"stats","size":[64,48],"samples":1}}
{"version":1,"request_id":"draft","command":{"op":"render","size":[128,96],"samples":2}}
{"version":1,"request_id":"film","command":{"op":"render","format":"exr","job":{"settings":{"width":512,"height":384,"samples":32},"output_space":"acescg","passes":true}}}
{"version":1,"request_id":"release","command":{"op":"clear"}}
```

Each reply echoes the protocol version and request ID and contains exactly one of `result` or `error`. For example, the second and sixth replies are

```jsonl
{"version":1,"request_id":"scene","result":{"loaded":true}}
{"version":1,"request_id":"release","result":{"loaded":false}}
```

A render before loading a scene returns

```json
{"version":1,"request_id":"draft","error":{"code":"no_scene","message":"Load a scene before rendering"}}
```

Use the error code for branching. Codes include `invalid_request`, `unsupported_version`, `unsupported_operation`, `limit_exceeded`, `no_scene`, `no_lightmap`, `invalid_handle`, `invalid_scene`, `invalid_material`, `render_failed` and `encode_failed`. Malformed envelopes, invalid UTF-8 and oversized frames return a null ID. The next line starts a new request. Fields are case-sensitive. Unknown fields are errors. Failed commands preserve the prepared scene and default job.

## Commands

* **describe** returns `loaded`, `operations`, `formats` for rendering, `map_formats` for light maps, `gpu_compiled`, `default_job`, `limits`, supported `working_spaces` and `output_spaces`, and the current `working_space` (null before loading). The `lightmap_sources` field lists sources in the retained camera frame or is null before capture. The GPU flag reports build support. A GPU job also needs a suitable physical adapter.
* **load** requires `scene`. Optional fields include `lights`, `working_space`, `materials`, `materialx_lights`, `buffers` and `images`. Successful loads replace the whole session, including any prepared project. Inline scenes use the renderer's default job.
* **set_materials** requires the complete `materials` array of MaterialX overrides. The result gives the new `bindings` count. Geometry, textures, lights and job defaults stay loaded.
* **render** accepts `format` (`png` by default, `exr` or `stats`), `job`, `size` as [width, height], `samples` and `seed`. Omit `job` to use the session defaults, including project and startup options. Supplying `job` replaces those defaults for one shot and fills missing fields from the renderer's built-in defaults. The three compact overrides apply last. Copy and edit `describe.result.default_job` to preserve project settings while changing other fields.
* **lightmap** accepts the same camera job and overrides as `render`, and retains the raw scene-linear frame for [relighting](#relighting-a-camera-frame). Choose `stats` (default), `exr` or [`exr_chunks`](#reading-large-exr-files).
* **relight** accepts an optional `mix` and returns `stats` (default), `exr` or `exr_chunks` from that frame without tracing new paths.
* **atlas** packs mesh UVs into a shared texture and retains the layout. **atlas_uvs** returns a page of triangle corners. **bake_atlas** uses the retained layout for a new lighting pass.
* **bake** requires a `settings` object. It samples lighting in a mesh's UV space and returns `exr` (default), `exr_chunks` or `stats`.
* **read_chunk** accepts an export `handle`, byte `offset` and requested `length`. It returns up to 1 MiB of EXR bytes in `data_base64`.
* **release** accepts an export `handle`, frees its encoded file and returns `{"released":true}`. The raw camera frame remains available for relighting.
* **clear** releases the scene and restores the built-in defaults. Restart a project worker to reload a discarded project.

For `render`, PNG and EXR results have `format`, `data_base64` (standard padded base64 file bytes) and `report`. The report includes `device`, `size`, actual primary `paths`, `working_space` and `output_space`. Pixels start at the top left. PNG uses straight alpha and display sRGB. EXR stores scene-linear premultiplied RGBA, optionally with extra passes.

For a small numerical reply, choose `"format":"stats"`. The worker traces the requested frame and skips image encoding. The result contains `format`, `report`, the four channel averages in `mean_rgba` and three channel maxima in `peak_rgb`. Values are scene-linear, premultiplied and in the requested output space, before display exposure or tone mapping. Transparent pixels count towards the mean. Disable extra passes for stats.

## Relighting a camera frame

After loading the triangle above, capture a frame and adjust the environment on mesh 7. The last request returns to the original lighting.

```jsonl
{"version":1,"request_id":"frame","command":{"op":"lightmap","size":[128,96],"samples":8}}
{"version":1,"request_id":"wall","command":{"op":"relight","mix":{"objects":{"7":{"environment":[2,2,2]}}}}}
{"version":1,"request_id":"grade","command":{"op":"relight","format":"exr","mix":{"sources":{"environment":[1,0.9,0.5]},"direct":1,"indirect":0.5,"exposure_stops":1}}}
{"version":1,"request_id":"original","command":{"op":"relight"}}
```

The capture always includes passes and disables denoising. Each reply includes `sources` and the capture's `report`. Its `paths` count describes the original trace. The `stats` result measures the mixed beauty and `exr` returns a multilayer image in `data_base64`.

Each mix starts from the retained raw frame. Source names include `environment` (including visible sky), `emission` and one `lamp_N` for each analytic light, numbered from zero. Use finite nonnegative RGB multipliers in the capture's working space. Under `objects`, key gains by the decimal ID of the first mesh seen by a camera sample. These gains multiply the corresponding global gains. Unknown source names and object IDs are errors. The `direct` and `indirect` controls scale the two path classes. Gains default to one. Global `exposure_stops` defaults to zero, and one stop doubles the result.

Use named `groups` to adjust several sources together or mute them. Each group needs a nonempty name and list of sources. A source can occur in at most one group. The group settings multiply the source and receiver gains. Temperature adds the same approximate blackbody tint as a project light, from 1,000 to 20,000 kelvin. Leave it out to keep the recorded tint. A disabled group contributes no light.

```jsonl
{"version":1,"request_id":"dawn","command":{"op":"relight","mix":{"groups":{"sky":{"sources":["environment"],"enabled":true,"intensity":0.7,"temperature_kelvin":3200,"color":[1,1,1],"direct":1,"indirect":0.5}}}}}
```

A successful `lightmap` replaces the retained frame. Successful `load`, `set_materials` and `clear` requests release it. Regular renders, UV bakes and failed requests leave it available. A `relight` before capture returns `no_lightmap`. Capture a new frame after changing the camera, geometry, materials or light placement.

## Interactive Light Mixer

Open an [editable frame](#reopening-a-frame-after-closing-the-worker) from the repository root. The desktop panel requires Python 3.9 or later with Tk 8.6. It starts one local worker and requires no editor or GPU.

```sh
PYTHONPATH=bindings/python python3 -m pentimento_renderer.mixer frame.exr --worker target/release/pentimento-render-agent
```

Choose a light and adjust intensity, tint, direct and indirect contributions. Choose an object by its Cryptomatte label to apply an additional RGB gain to just that receiver. The global controls affect the whole frame. **Compare original** changes only the preview. **Reset all** clears the edits. **Copy mix JSON** puts the active settings on the clipboard for use as the worker's `mix` argument.

The default sRGB preview clips highlights. For an ACES display transform, add `--ocio CONFIG DISPLAY VIEW` with a local OCIO config, its sRGB display name and its view name. Install the [optional OCIO client](#display-previews-and-external-color-processing) first. The sampled view affects the preview alone.

**Export editable EXR** writes the mixed full-resolution beauty and the original linear contributions to a new path. Reopening in this panel starts from neutral controls. Keep the mix JSON to reproduce a particular set of adjustments. The exporter requires a filesystem supporting hard links. It refuses to overwrite existing files.

## Baking an object's UV map

The triangle above has no UVs. Supply one UV pair per triangle corner in index order, or omit `uvs` to use existing mesh UVs.

```jsonl
{"version":1,"request_id":"baked","command":{"op":"bake","settings":{"object":7,"width":256,"height":256,"samples":16,"padding":4,"uvs":[[0,0],[1,0],[0.5,1]],"output_space":"acescg"}}}
```

The worker returns `object`, `report` and an inline EXR, a chunked export handle or a numerical summary. Baked RGB is diffuse irradiance divided by π before applying the receiver's albedo. Padded texels retain RGB at zero coverage. The EXR has a separate `coverage` channel. For `stats`, `mean_rgba` averages the straight RGB values across all texels including padding, with mean coverage in A. See [baking](baking.md) for settings and UV requirements.

## Shared atlas

Send these requests after loading the triangle above. The IDs shown assume the first successful pack in the session. Use the returned `atlas_id` for subsequent requests.

```jsonl
{"version":1,"request_id":"pack","command":{"op":"atlas","settings":{"objects":[7],"width":512,"height":512,"mode":"repair","padding":4}}}
{"version":1,"request_id":"corners","command":{"op":"atlas_uvs","atlas_id":1,"object":7,"offset":0,"count":4096}}
{"version":1,"request_id":"probe","command":{"op":"bake_atlas","atlas_id":1,"samples":2,"format":"stats"}}
{"version":1,"request_id":"game","command":{"op":"bake_atlas","atlas_id":1,"samples":32,"bounces":3,"output_space":"acescg","format":"exr_chunks"}}
```

An empty selection includes all meshes. Layout replies include texture size, gutter padding, actual texels per metre and a list of mesh IDs, face counts and regeneration flags. Set `texels_per_meter` for a fixed density. `repair` preserves valid UV charts and regenerates missing or invalid layouts. `generate` builds all charts from geometry. `preserve` requires usable existing UVs. See [baking](baking.md).

Page offsets and counts use triangles. The response clips the last page and returns three UV pairs per triangle, in original corner order, plus a chart ID per triangle. The page limit is `limits.atlas_page_faces` in `describe`. Write a secondary UV set, splitting vertices at chart seams. Reuse the same ID for changes to sampling, seed, seconds, bounces, output color or material bindings. A successful repack, scene load, clear or material change involving vertex displacement expires it. A failed replacement leaves the layout unchanged. Atlas IDs and chunk handles are separate. Atlas bakes default to stats and support the same EXR formats as ordinary bakes.

## Reading large EXR files

For a detailed 1080p light map, request `"format":"exr_chunks"` on `lightmap`, `relight`, `bake` or `bake_atlas`. For ordinary stills, `render` and progressive `finish` accept the same format, including multichannel passes. The worker encodes the complete file in memory and returns a numeric session-local `handle` and `byte_length` alongside the usual report. This keeps individual replies small. The encoded file may be up to 1 GiB. A failed export leaves the previous handle usable.

Each `read_chunk` uses a zero-based byte offset inside the file and a length from 1 through 1,048,576. The response echoes `handle` and `offset` and gives the actual `length`, which can be shorter at the end of the file. Decode each base64 block separately before concatenating the bytes. You can retry a read at any valid offset.

This example uses `send` from the [Python client](../examples/rendering/agent.py) with a loaded worker. The client writes to a new file.

```python
import base64

limit = send(worker, "info", op="describe")["limits"]["chunk_bytes"]
export = send(worker, "frame", op="lightmap", size=[1920, 1080],
              samples=8, format="exr_chunks")
handle = export["handle"]
try:
    with open("frame.exr", "xb") as output:
        offset = 0
        while offset < export["byte_length"]:
            block = send(worker, f"part-{offset}", op="read_chunk",
                         handle=handle, offset=offset, length=limit)
            data = base64.b64decode(block["data_base64"], validate=True)
            if block["offset"] != offset or not data or len(data) != block["length"]:
                raise ValueError("Incomplete EXR block")
            output.write(data)
            offset += len(data)
finally:
    send(worker, "done", op="release", handle=handle)
```

A session holds one encoded file. A successful new chunked export replaces it. Successful `release`, `load`, `clear` and `set_materials` operations discard it. Subsequent reads or releases of an expired handle return `invalid_handle`. Inline exports and numerical summaries leave the encoded file available.

## Inline scenes

Use metres, world Y up and linear Rec.709 colors for material constants, vertex colors and lights. Choose `rec709` (inline default) or `acescg` (saved project default) for transport. See the [scene records](../crates/renderer/src/input.rs) for all fields.

* `scene.meshes` contains indexed triangles. Assign a unique unsigned 64-bit `id`, XYZ `positions`, flat zero-based `indices` in triples and a `material` index into `scene.materials` (default 0). Optional per-vertex arrays are `normals`, `uvs` and RGBA `colors`. The optional `transform` is a column-major 3×3 matrix followed by translation.
* `scene.materials` contains surface records. An empty object is white. Examples of fields are RGBA `base_color`, RGB `emission`, `roughness`, `metallic`, `transmission`, `ior` and a `base_texture` index into `scene.textures`.
* `scene.textures` contains `width`, `height` and row-major `rgba` byte arrays. Optional `srgb` and `repeats` default to false. Only base color and emission texture slots decode sRGB. Normal and other data maps stay linear. For wide-gamut color, replace `rgba` with one signed, straight linear AP1 quadruple per pixel, for example `{"width":1,"height":1,"acescg":[[3,-0.125,0.25,1]]}`. Leave `srgb` false. Alpha must be in [0, 1]. See [color management](color-management.md).
* `lights` defaults to a white RGB `environment` and empty `sources`. Each source has `kind`, RGB `color`, `intensity` and optional `shadows` (default true). A `point` uses XYZ `position` and total isotropic power. A `directional` light uses XYZ `direction` towards the source and normal irradiance.
* A `spot` takes a `position`, outgoing `direction`, `inner_angle` and `outer_angle` in radians measured from the beam axis. Use 0 ≤ inner ≤ outer ≤ π/2 with outer greater than zero. Intensity is watts per steradian on axis. The transition uses a smooth falloff in cosine space.
* A `rectangle` or `disk` has a `center` and two full edge or diameter vectors `axis_u` and `axis_v`. Their cross product points out of the emitting side. Intensity scales radiance, so increasing the area increases total power. General CPU and hybrid transport use sampled visibility and multiple importance sampling. Both [resident integrators](resident-lights.md) also support these sources.
* Optional `materialx_lights` entries contain inline `xml`, an optional top-level lightshader `name`, optional `properties` and `shadows` (default true). These lights follow the built-in sources in the `lamp_N` sequence. The combined limit is 128 lights. Use the [MaterialX guide](materialx-coverage.md) for supported ports, units and attenuation. Both shader lights and [homogeneous volumes](volume.md) work in the general CPU and hybrid paths.
* The command-level `materials` array assigns [MaterialX surfaces](renderer.md#materialx) by mesh ID. Each record has `object`, inline `xml` and optional material `name`. Use `images` such as `[{"key":"paint.png","texture":0}]` to resolve literal filename keys to texture indices. Both keys and indices must be unique. MaterialX uses the graph's color labels and addressing settings. Unlabeled inline image nodes use the texture encoding. Unmarked color literals default to linear Rec.709. Bind concrete UDIM tiles separately. External includes and arbitrary shader code are unsupported.

## Uploading geometry and textures

Use the [Python client](../bindings/python/pentimento_renderer/__init__.py) to send packed arrays across multiple requests. This example loads a signed, scene-linear texture without clipping its red or green channels.

```python
from array import array
from pentimento_renderer import Worker

with Worker("target/release/pentimento-render-agent") as worker:
    buffers = [
        worker.upload("positions", array("f", [-5,-5,0, 5,-5,0, 0,5,0]), mesh=0),
        worker.upload("indices", array("I", [0,1,2]), mesh=0),
        worker.upload("uvs", array("f", [0,0, 1,0, 0.5,1]), mesh=0),
        worker.upload("texture", array("f", [-0.25,4,0.125,1]), size=[1,1],
                      format="rgba32f", source_space="acescg"),
    ]
    scene = {"materials": [{"unlit": True, "base_texture": 0}], "meshes": [{"id": 7}]}
    worker.request("load", scene=scene, working_space="acescg", buffers=buffers)
    print(worker.request("render", format="stats", size=[64,48], samples=1))
```

For direct protocol use, call `begin_upload` with a positive `byte_length` divisible by four. Append `upload_chunk` requests with the returned `upload_id`, byte `offset` starting at zero and `data_base64` (at most 1 MiB decoded per chunk). Use the returned offset for the next chunk. When `complete` is true, include that ID once in the `load` command's `buffers` array.

* Mesh bindings have `upload_id`, `target` and a zero-based `mesh` index into `scene.meshes`. Use tightly packed little-endian f32 triples for `positions` and `normals`, pairs for `uvs`, RGBA for `colors` and little-endian u32 for `indices`. Leave the corresponding inline array empty.
* Texture bindings have `upload_id`, `target` set to `texture`, `size` as [width, height], `format` and optional `repeats`. Textures append after inline entries in binding order. Use row-major straight RGBA. Set `source_space` for color to convert RGB into signed linear ACEScg. It is required for little-endian `rgba32f`. Omit it on `rgba8` numeric maps to preserve the bytes.

The worker reserves at most 512 MiB across 4,096 pending buffers. Expanded uploads in a load also have a 512 MiB limit. A successful load consumes the listed handles. Failed loads preserve the pending uploads and the previous scene. Use `discard_upload` with an `upload_id` to release one buffer or `clear` to discard the scene and all uploads.

## Changing materials between shots

For the triangle above, send these requests after loading it and before clearing it. The first request assigns an unlit green surface to mesh 7. The second measures the image and the third restores the original surface.

```jsonl
{"version":1,"request_id":"green","command":{"op":"set_materials","materials":[{"object":7,"xml":"<materialx version='1.39'><surface_unlit name='green' type='surfaceshader'><input name='emission_color' type='color3' value='0,1,0'/></surface_unlit></materialx>"}]}}
{"version":1,"request_id":"measure","command":{"op":"render","format":"stats","size":[64,48],"samples":1}}
{"version":1,"request_id":"restore","command":{"op":"set_materials","materials":[]}}
```

The first reply contains `"result":{"bindings":1}`. Include every override to keep. Omitted objects return to their authored surfaces, including objects with overrides supplied at project startup. Each mesh ID may appear once. A failed compilation, missing image, invalid target or other error leaves all previous overrides active.

Use the same binding records as in `load.materials`. The worker reuses image keys supplied by the last successful inline load or by `--image KEY FILE` when starting a project worker. Sending an empty override array retains these images. A new successful load or `clear` discards them.

## Job fields

The built-in job uses a 512×512 CPU film, eight samples per pixel, three bounces and seed 1. The [job records](../crates/renderer/src/shot/native.rs) and [camera settings](../crates/renderer/src/lib.rs) define the full defaults.

| Field | Meaning |
| --- | --- |
| `settings` | `width`, `height`, `samples`, `bounces`, `seed`, XYZ `eye` and `target`, `vertical_fov` in degrees, linear PNG `exposure` multiplier, `transparent` and `seconds` |
| `view` | Optional `sampler` (`independent` or `halton`), `aperture` as f-number, `focus` distance, `bloom` and PNG `tone` (`none`, `reinhard`, `neutral`, `aces`, `agx`, `filmic` or null for the preview curve) |
| `device` | `cpu` or `gpu`. The hybrid GPU path traces batches on hardware and shades on CPU. |
| `noise_threshold` | Optional relative standard error in (0, 1] for adaptive sampling |
| `passes`, `denoise` | Independent booleans. Extra passes require EXR. |
| `output_space` | `rec709` by default. EXR and stats also accept `acescg` and `aces2065-1`. |

### Choosing a sampler

For fixed-sample CPU and hybrid camera jobs try `"view":{"sampler":"halton"}` inside `job`. This includes camera light maps and progressive CPU sweeps. Each pixel gets a seeded rotation of the first 16 Halton dimensions, then independent samples. The sample index is stable across checkpoint restores and changes in the number of threads. Volumes use a separate random stream.

The default `independent` sampler supports adaptive sampling and both resident GPU modes. These modes reject Halton. In the [direct-light comparison](renderer-reference.md) Halton reduced integration error at 256 samples but increased it slightly at four samples. Test on representative scenes before committing to a sample count.

## Limits and embedding

Each request allows 16 MiB before the line ending. Use a nonblank string ID up to 128 UTF-8 bytes without control characters. Inline loads allow 4,096 meshes, 4,096 surface records, 1,024 textures, 128 light sources, 1 million vertices, and 500,000 triangles. Both `load` and `set_materials` allow 256 MaterialX bindings of up to 4 MiB XML each. The total request cap still applies.

Shots and UV bakes allow 8,192 pixels per side, 8,388,608 pixels overall, 4,096 samples per pixel, 64 bounces and 268,435,456 requested primary paths. Extra passes allow 1,048,576 pixels for inline EXR and the full 8,388,608 pixel budget for `exr_chunks`. A `lightmap` capture allows 2,097,152 pixels, including 1920 × 1080. Capture memory also depends on source count and overlapping objects. For UV bakes, supply at most 1,500,000 corner UVs and up to 64 padding texels. Inline image replies allow 96 MiB before base64. The separate [chunked export limits](#reading-large-exr-files) appear in `describe.result.limits` as `chunk_bytes` and `export_bytes`. Hardware and available memory can impose lower limits. Jobs run synchronously. Apply a client-side process timeout if needed.

Rust clients can use `pentimento_renderer::agent::Session::default()` and `request_json(&mut self, line: &str) -> String` without spawning a process. Use `Session::from_renderer(renderer, defaults)` for a prepared scene. Chain `.with_images(images)` with a `HashMap<String, Arc<image::DynamicImage>>` to make decoded project images available to future materials. For raw pixels without JSON and base64, call `Renderer::render` directly and iterate `Frame::pixels()`.

## Display previews and external color processing

The [Python package](../bindings/python) wraps one local worker, including request IDs, errors, bounded reads and handle release. Install with `pip install ./bindings/python` or put that directory on `PYTHONPATH`. The executable is separate. The optional `ocio` extra enables OpenColorIO. This example uses the built-in studio config shipped with OpenColorIO 2.6.

```python
import PyOpenColorIO as ocio
from pentimento_renderer import Worker
from pentimento_renderer.ocio import install_srgb, processor, transform

config = ocio.Config.CreateFromBuiltinConfig("studio-config-v5.0.0_aces-v2.1_ocio-v2.6")
display, view = "sRGB - Display", "ACES 2.0 - SDR 100 nits (Rec.709)"
cpu = processor(config, display, view)
with Worker("target/release/pentimento-render-agent") as worker:
    worker.request("load", scene={}, working_space="acescg")
    worker.request("lightmap", size=[640, 360], samples=4, job={"output_space": "acescg"})
    install_srgb(worker, cpu, view)
    png_bytes = worker.preview("view")
    report, pixels = worker.linear("view")
    straight_display_rgba = transform(pixels, cpu)
    export = worker.request("relight", format="exr_chunks")
    with worker.chunks(export) as blocks, open("lighting.exr", "wb") as output:
        for block in blocks:
            output.write(block)
```

Use `worker.linear(size=[640,360], samples=4, job={"output_space":"acescg"})` for an ordinary render. For other output spaces build the processor with `space=report["output_space"]`. The optional `names` argument maps worker spaces to config-specific names. For HDR and monitor-specific views use the host processor directly on the float image. The host owns the config, look selection and output device. Tests in [render_client.py](../tests/agent/render_client.py) accept a worker path and optional `--ocio` with PyOpenColorIO 2.6 and Pillow installed.

* **render** supports `format:"rgba32f"` for top-down, tightly packed little-endian float32 premultiplied RGBA in the reported output space. Read this via the same handle protocol as `exr_chunks`. A successful chunked export replaces the previous handle. No display transform is applied.
* **set_display** accepts `name` (1–256 bytes), `size` (4n+1 from 5 to 65), optional `exposure_stops` (−32 to 32) and `data_base64`. Supply encoded sRGB triplets as contiguous little-endian float32, red index fastest, on the signed ACEScg grid returned by Rust `DisplayLut::lattice`. The Python helper builds the same grid. Each view replaces the previous one on success, survives scene loads and expires on clear. Inspect it via `describe.display`.
* **render** with `format:"preview"` uses that view to return a straight-alpha sRGB PNG. It converts unpremultiplied RGB to ACEScg, applies exposure and tetrahedral interpolation and preserves alpha. Preview inputs clip to the sampled range [−4, 64]. Approximation error depends on gamut, processor and grid size. This path leaves ordinary PNG, linear EXR, numeric passes and retained samples unchanged.
* **receivers** returns the capture report, sources, total number of objects, offset and up to 256 objects. Each entry has a decimal string `id` for mix keys and its Cryptomatte `label`. Start with `offset` zero, then increment by the number of objects returned. The catalog includes off-camera geometry.
* **view** accepts `format` set to `png` (linear to sRGB, clipping outside the display range), `preview` (installed view) or `rgba32f` (full precision). Use an optional `mix` matching relight. For either PNG option, `downsample` from 1 to 64 averages square blocks of premultiplied linear samples before conversion. The returned `size` gives the preview dimensions. The report retains the original resolution. Neither operation retraces the scene.

In Rust call `Frame::display_png` or `FrameLightmap::display_png` with a validated `DisplayLut` and an exposure. The Rust library accepts edges up to 129. The worker bounds the edge at 65 to keep uploads inside its line limit.

## Object-specific shader inputs

Each MaterialX binding in `load` and `set_materials` accepts optional `properties`. Supply a JSON object keyed by the graph's `geompropvalue` names, for example `{"finish":{"type":"color3","value":[0.2,0.4,0.6]}}`. Types include boolean, integer, float, vector2 through vector4, color3 or color4, string and filename. Filenames resolve only to image keys supplied by the host. Colors use scene-linear Rec.709. Missing properties use graph defaults. Type errors reject the replacement and leave prior bindings intact. A float `pentimento:frame` supplies the frame node independently of seconds. See the [MaterialX coverage report](materialx-coverage.md).

## GPU-resident rendering

For supported Lambertian scenes send `render_diffuse_gpu`. For [isotropic GGX and dielectric glass surfaces](renderer.md#resident-ggx-surfaces) use `render_ggx_gpu`. Both operate with the same format, size, sample and seed fields as `render`. Omit the job to request GPU with the session defaults. An explicit job requires `"device":"gpu"`. Unsupported features, disabled GPU builds and missing adapters fail the command. See [device requirements and example](renderer.md#resident-diffuse-scenes). The general `render` command keeps its CPU and hybrid modes.

## Scattering controls on retained frames

`mix.diffuse`, `mix.specular`, `mix.transmission` and `mix.volume` are nonnegative scalars defaulting to one. They multiply source, group and direct or indirect gains. Classification follows the first scattering event seen from the camera. Diffuse includes the subsurface approximation, specular includes coat and metallic reflection, and transmission includes backlit sheets and refraction. Volume controls single scattering on the first camera segment. Visible emitters and sky have no scattering event. Adjust those with source and direct controls. Fixed foreground or haze responds to exposure.

The EXR contains a second reconstruction of the original beauty. Add `fixed`, `visible` and the eight RGB layers `diffuse.direct`, `diffuse.indirect`, `specular.direct`, `specular.indirect`, `transmission.direct`, `transmission.indirect`, `volume.direct` and `volume.indirect`. The source layers are an alternative partition of the same light. Adding both partitions double counts radiance.

## Reopening a frame after closing the worker

Use `{"op":"archive"}` after capture to retain a fully editable frame in one EXR. Supply an optional `mix` to set the exported beauty. The result is an `exr_chunks` handle. Read it exactly like any other large export. Keep this file intact. Ordinary EXRs omit the extra data for continuing an edit. The [1080p example](../examples/rendering/archive.py) closes the original worker, starts another process and checks both the original and modified light levels.

```sh
python3 examples/rendering/archive.py target/release/pentimento-render-agent frame.exr
target/release/pentimento-render-agent --lightmap frame.exr
```

The startup argument opens a local file up to 1 GiB. JSON commands cannot open paths. The new worker has `loaded:false` and a populated `lightmap_sources` list. Use `relight`, `view` and `archive` immediately. No original geometry, GPU or materials are required. Each mix starts from the ungraded capture. A new scene or clear drops the frame.

Rust callers can use `FrameLightmap::archive_exr`, `FrameLightmap::from_archive` and `Session::from_lightmap`. The flat file includes viewer-friendly compositing and Cryptomatte layers plus the versioned `pentimento/lightmap/v2` attribute and `replayN.*` channels. Version 1 archives reopen with zero volume contribution. Each slot carries a receiver index and sample count as unsigned integers and the nonzero working-space contributions as float32. A slot represents a distinct receiver at that pixel. Its order can differ from Cryptomatte ranking. Rewriting the file through a compositor can strip channels or convert precision. Keep the original archive for future editing.

Storage grows with the number of contributing lights and overlapping objects. This version allows up to 128 receiver slots, 4096 total channels and 4 MiB of encoded object metadata, subject to available memory and the existing worker limits. For delivery alone use ordinary EXR or `exr_chunks`.

## Progressive CPU rendering

The worker retains one CPU accumulation in addition to its light map. Send a small number of sweeps per call to control response time. The JSON worker processes one command at a time, so cancellation takes effect between commands. Rust callers can also cancel inside a sweep and persist a checkpoint for a later process.

```python
with Worker("target/release/pentimento-render-agent") as worker:
    worker.request("load", scene={}, working_space="acescg")
    run = worker.request("begin", size=[640, 360], samples=16,
                         job={"denoise": True, "output_space": "acescg"})
    handle = run["job_id"]
    while not run["progress"]["complete"]:
        run = worker.request("advance", job_id=handle, samples=4, format="stats")
        print(run["progress"]["paths"], run["frame"]["mean_rgba"])
    report = worker.request("finish", job_id=handle, format="stats")
```

* **begin** accepts the same CPU job, size, sample target and seed as `render`. Omit format. A successful begin replaces any previous accumulation. Inspect the current `job_id` and progress with `describe.progressive`.
* **advance** accepts `job_id`, `samples` and optional `format`. A zero count reads the current state. Omit format to get only progress. Otherwise `frame` contains an unfiltered preview of the requested type. Adaptive sampling can complete early. Use `progress.complete` to decide when to finish.
* **finish** takes `job_id` and `format`. It consumes the completed job and applies requested filtering and passes once. Validate the output format and size before final delivery. Extra passes require EXR.
* **cancel** discards a job by ID. Successful scene or material changes and clear retire the ID. Ordinary shots, display changes and rejected replacements leave the accumulation available.

The Rust [progressive example](../crates/renderer/src/shot/native/progressive.rs) shows checkpoint and restore. Use a stable scene revision covering all lighting, texture and graph inputs. Checkpoints are local trusted data, tied to a job and compatible renderer build.
