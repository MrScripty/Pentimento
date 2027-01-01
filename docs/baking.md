# Baking diffuse lightmaps

Bake the light reaching one mesh into its UV layout or several meshes into a shared atlas with the [standalone renderer](../crates/renderer/README.md) or the [render agent](render-agent.md). This is a native CPU operation. It works without a camera or display.

Each RGB texel stores **scene-linear incident diffuse irradiance divided by π**. To shade a matte surface, multiply this by its diffuse albedo in the same linear color space. A white surface facing a directional light of intensity π receives the light's RGB color. The bake includes direct and indirect diffuse illumination, so adding the same direct light again at runtime would double count it.

## Try a known result

Run the render agent and send these three JSON lines on the same connection. The first request loads a square facing positive Z, with a dark material and a white directional light. The second requests statistics. The third returns a lightmap in ACEScg.

```jsonl
{"version":1,"request_id":"scene","command":{"op":"load","scene":{"materials":[{"base_color":[0.1,0.1,0.1,1]}],"meshes":[{"id":7,"positions":[[0,0,0],[1,0,0],[1,1,0],[0,1,0]],"indices":[0,1,2,0,2,3],"uvs":[[0,0],[1,0],[1,1],[0,1]]}]},"lights":{"environment":[0,0,0],"sources":[{"kind":"directional","direction":[0,0,1],"intensity":3.14159265,"color":[1,1,1]}]}}}
{"version":1,"request_id":"check","command":{"op":"bake","settings":{"object":7,"width":16,"height":16,"samples":1,"bounces":0},"format":"stats"}}
{"version":1,"request_id":"uv","command":{"op":"bake","settings":{"object":7,"width":256,"height":256,"samples":16,"padding":4,"seconds":0.25,"output_space":"acescg"},"format":"exr"}}
```

The check should report 256 paths and a mean near `[1, 1, 1, 1]`. The fourth statistic is UV coverage. The mean includes the whole image, including padding and empty space. For the EXR reply, decode `result.data_base64` into a binary file. Worker limits are available through `describe`.

## Use the Rust API

This example takes a prepared scene with object 7. The renderer retains the scene between requests.

```rust
use pentimento_renderer::{BakeSettings, ColorSpace, Renderer};

fn lightmap(renderer: &mut Renderer) -> Result<Vec<u8>, String> {
    let settings = BakeSettings {
        object: 7,
        width: 1024,
        height: 1024,
        samples: 64,
        bounces: 2,
        padding: 8,
        output_space: ColorSpace::AcesCg,
        ..Default::default()
    };
    let map = renderer.bake(&settings, |_, _| true)?
        .ok_or("Bake cancelled")?;
    assert_eq!(map.pixels().len(), map.coverage().len());
    map.exr()
}
```

The progress callback receives completed work and total work, counting image rows and padding passes. Large rows can report the same value several times. Return false to cancel and receive `Ok(None)`. The map owns its RGB and coverage arrays. Both are row-major with UV (0, 0) at the top left.

| Setting | Default | Meaning |
| --- | --- | --- |
| `object` | 0 | ID of the mesh receiving light. Other objects still cast shadows and contribute bounced light. |
| `width`, `height` | 512 each | Texel dimensions. The Rust API allows up to 16,384 per edge and 16,777,216 texels in total. |
| `samples`, `seed` | 8, 1 | Fixed paths per covered texel and deterministic seed. The Rust API accepts 1 to 65,536 samples. |
| `bounces` | 2 | Additional interactions, up to 64. Zero includes direct lamps, visible mesh emission and the lighting environment. |
| `padding` | 4 | Up to 64 rounds of dilation to neighboring texels, including diagonals. |
| `uvs` | empty | Optional UV pairs in triangle corner order. Empty selects the mesh's original coordinates. |
| `seconds` | 0 | MaterialX time in seconds. Poses and prepared lights stay fixed. |
| `ao_distance` | omitted | Positive maximum distance in meters for an optional ambient visibility and bent normal pass. |
| `directional` | false | Add three signed RGB coefficients per texel for shading with a varying normal. |
| `per_light` | false | Keep a separate direct and indirect RGB layer for each ungrouped light source. |
| `light_groups` | empty | Named sets of sources combined during baking. |
| `output_space` | `rec709` | Linear `rec709`, `acescg` or `aces2065-1` output. The renderer retains its prepared working space. |

## Pack several objects into one map

For a shared atlas, first generate a layout. Keep it alongside your runtime meshes. Reuse the same layout for different lights, seeds or sample counts.

```rust
use pentimento_renderer::{AtlasLayout, AtlasSettings, BakeSettings, Renderer};

fn shared(renderer: &mut Renderer) -> Result<(AtlasLayout, Vec<u8>), String> {
    let layout = renderer.atlas(&AtlasSettings {
        objects: vec![7, 8],
        width: 1024,
        height: 512,
        padding: 4,
        ..Default::default()
    })?;
    let settings = BakeSettings { samples: 32, bounces: 2, ..Default::default() };
    let map = renderer.bake_atlas(&layout, &settings, |_, _| true)?
        .ok_or("Bake cancelled")?;
    Ok((layout, map.exr()?))
}
```

An empty `objects` list selects every mesh. Other scene geometry still contributes shadows and bounced light. The layout owns the resolution, padding and UVs. Leave `BakeSettings.object` at zero and `BakeSettings.uvs` empty for this call. Save `AtlasLayout` with Serde and reuse it only with matching mesh IDs, topology and triangle order. The baker checks lengths, coordinate bounds and overlaps. It cannot detect every change to vertex order or geometry.

| `AtlasSettings.mode` | How the baker finds charts |
| --- | --- |
| `repair` (default) | Repack the existing UV islands. Regenerate the object's entire layout when UVs are missing, folded or degenerate. |
| `preserve` | Retain each island's shape and seams. Fail if an island has invalid UVs. Disconnected islands with stacked UVs get separate space. |
| `generate` | Group adjacent faces with similar world-space normals. Project each group onto a plane and split it further if needed to avoid folds. |

All modes rotate, scale and translate charts. The default 1024 × 1024 atlas reserves four full texels on every side of a chart, including along the image borders. Set `texels_per_meter` to a positive number for a fixed target in world units, assuming one unit equals one meter. At 32 texels per meter, a one-square-meter chart covers 1,024 texels before gutters. This controls the average per chart. Stretched UVs can still have uneven local resolution. The packer tries both orientations of a shelf layout. With no target it searches for a high density that fits. With a target it reports failure if the charts cannot be packed at that density. Complex concave shapes can leave unused space.

The agent exposes the same workflow. After the square example above, request a layout, fetch its two triangles and bake the map. Substitute the returned `atlas_id` if it differs from 1.

```jsonl
{"version":1,"request_id":"layout","command":{"op":"atlas","settings":{"objects":[7],"width":256,"height":256,"padding":4,"mode":"repair"}}}
{"version":1,"request_id":"corners","command":{"op":"atlas_uvs","atlas_id":1,"object":7,"offset":0,"count":2}}
{"version":1,"request_id":"map","command":{"op":"bake_atlas","atlas_id":1,"samples":16,"bounces":2,"output_space":"rec709","format":"exr"}}
```

Use the returned object list to page through each mesh. Both `offset` and `count` refer to triangles, up to 4,096 per page. Each page contains one atlas-wide chart ID and three UV pairs per triangle. The worker retains one layout until a new atlas or scene replaces it or the scene is cleared. Save the UVs before replacing the layout.

## Prepare UVs for a game

For a generated atlas, assign `AtlasObject.uvs` to the secondary texture coordinates. For triangle `t` and corner `k`, fetch the source vertex at `indices[3*t+k]` and append `uvs[3*t+k]` to its attributes. Keep material UVs, normals, tangents and any skinning data from the source vertex. Duplicate vertices at lightmap seams or emit an unindexed triangle list. Bind the same linear lightmap to every receiver with the full UV rectangle. The coordinates already include the atlas transform.

For a single-object bake with your own UVs, use a unique layout in the unit square. Overlaps, zero-area UV triangles, degenerate geometry and out-of-range coordinates cause an error. Edges and corners can touch. For tiled material UVs, supply a separate layout in `settings.uvs`. It contains one pair per **index**, allowing seams at shared vertices. The example square's equivalent secondary layout is `[[0,0],[1,0],[1,1],[0,0],[1,1],[0,1]]`. The original UVs still drive material textures and normal maps.

Leave enough space between charts for padding on both sides and the mip levels used by the game. The baker clips each triangle to each touched texel. A tiny island is covered even if no texel center falls inside it. Distinct islands in the same texel share its samples in proportion to covered area. Separate those islands or increase resolution if they need different lighting.

The EXR contains 32-bit `R`, `G`, `B` and `coverage` channels with tagged chromaticities. Import RGB as linear data, converting its primaries to the game's working space. Keep RGB in the gutters when generating mipmaps. Coverage is the fraction of a texel inside a chart and stays zero in the gutters. Multiplying by it would destroy that padding. Apply exposure and the display transform after shading.

### Load a lightmap in Bevy

The [Bevy integration test](../crates/scene/tests/baked_game.rs) bakes two panels and renders them with different matte materials. It uses linear Rec.709 output. The `texture` function decodes the EXR, copies unclipped RGB into an opaque `Rgba16Float` image and selects linear filtering. For your own meshes, find each object's layout by ID, duplicate the indexed vertices, then install its UVs and attach a `Lightmap` component.

```rust
mesh.duplicate_vertices();
mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, object.uvs.clone());
let lightmap = bevy::pbr::Lightmap {
    image: shared_image.clone(),
    uv_rect: Rect::new(0., 0., 1., 1.),
    bicubic_sampling: false,
};
```

Set `StandardMaterial.lightmap_exposure` to 1 and leave camera exposure as a separate artistic control. The test disables ambient and real-time lighting and compares the linear HDR frame with the two original lights' calculated contributions. Run the asset test on CPU, then the optional frame test on a machine with a graphics adapter.

```sh
cargo test -p pentimento-scene --features agent --test baked_game
cargo test -p pentimento-scene --features agent --test baked_game -- --ignored --nocapture
```

## Use a normal map with directional lighting

For small normal changes in a custom game shader, set `BakeSettings.directional` to true. This works with both `Renderer::bake` and `Renderer::bake_atlas`. With the agent, include `"directional":true` inside `bake.settings` or directly in the `bake_atlas` command.

```jsonl
{"version":1,"request_id":"directions","command":{"op":"bake_atlas","atlas_id":1,"directional":true,"samples":128,"bounces":2,"format":"exr_chunks"}}
```

The regular RGB and coverage channels remain available. The EXR gains three signed RGB groups named `axisX`, `axisY` and `axisZ`. For example, `axisY.G` is the green contribution from the world Y coefficient. The Rust accessor `map.directions()` returns an optional slice with one `[[f32; 3]; 3]` per texel in X, Y, Z order. Import each group as signed linear floating-point data in the same primaries as the material. Use the same filtering and UVs for all three. In a shader, transform the normal into the bake's world coordinates before evaluating the light.

```glsl
vec3 n = normalize(worldNormal);
vec3 incidentOverPi = texture(axisX, uv1).rgb * n.x
                    + texture(axisY, uv1).rgb * n.y
                    + texture(axisZ, uv1).rgb * n.z;
vec3 diffuse = albedo * incidentOverPi;
```

Use this diffuse result once. Bevy's standard `Lightmap` consumes only the regular RGB. For a flat receiver with an unchanged normal, the expression reproduces the baked RGB within floating-point error. It keeps the original set of visible, front-facing sources fixed. A large tilt can turn a visible light behind the normal, produce a negative estimate or expose light the bake never saw. Use the regular map for such cases. Directional baking samples the hemisphere uniformly to estimate grazing light, so a smooth sky may need more samples. The extra coefficients add 36 bytes per texel before compression.

## Bake ambient visibility and bent normals

Set `BakeSettings.ao_distance` to `Some(radius)` for nearby occluders within that many meters. This adds a cosine-weighted shadow ray to each receiver sample using its own random sequence. It works independently of the light sources, bounce count and `directional` flag. The `paths` statistic counts receiver samples and excludes these extra shadow rays.

```jsonl
{"version":1,"request_id":"nearby","command":{"op":"bake","settings":{"object":7,"width":256,"height":256,"samples":64,"bounces":0,"ao_distance":0.25},"format":"exr"}}
{"version":1,"request_id":"both","command":{"op":"bake_atlas","atlas_id":1,"ao_distance":0.25,"directional":true,"samples":128,"format":"exr_chunks"}}
```

The EXR `AO` channel stores the fraction of ambient light that reaches the surface. White means open, black means blocked. Alpha masks, partial coverage and colored glass follow the ordinary shadow path, with transmitted color reduced to luminance. A ceiling half a meter above a flat receiver blocks three quarters of the cosine-weighted hemisphere at a one-meter radius when it spans the whole search region. It has no effect at a quarter-meter radius.

The signed `bentNormal.X`, `bentNormal.Y` and `bentNormal.Z` channels point toward the average unblocked direction in world space. Fully blocked texels fall back to the mean surface normal where defined. In Rust, `map.visibility()` returns these three components followed by `AO` for each texel. Import all four channels as data, preserve gutters and renormalize the vector after texture filtering. A game can use that direction to sample a diffuse environment and scale the result by `AO`. Applying the same occlusion to baked lighting would double-count shadows.

## Separate lights for runtime adjustments

Set `per_light` to true for a separate pair of RGB layers for every source. The available sources are `environment` for the sky, `emission` for all luminous meshes together and `lamp_0`, `lamp_1` and so on for analytic lights in scene order. The first two sources are present even when dark. To save space, specify `light_groups` and give each source at most one group. Unassigned sources share an `other` group unless `per_light` is true, which keeps them separate.

```jsonl
{"version":1,"request_id":"lamps","command":{"op":"bake","settings":{"object":7,"width":256,"height":256,"samples":32,"per_light":true},"format":"exr_chunks"}}
{"version":1,"request_id":"day","command":{"op":"bake_atlas","atlas_id":1,"light_groups":{"daylight":["environment","lamp_0"]},"samples":64,"format":"exr_chunks"}}
```

The second example combines the sky and first lamp into `daylight`. The EXR channels `light.daylight.direct.R`, `.G` and `.B` contain light reaching the receiver without scattering from another surface. `light.daylight.indirect.R`, `.G` and `.B` contain the rest of that group's contribution, including reflections and transmission. Zero bounces leave every indirect layer black. The renderer records contributions during the same lighting pass and applies padding to every layer.

In Rust, `map.light_groups()` returns a slice of `BakedLightGroup`. Each entry lists its `name` and `sources` along with the `direct` and `indirect` arrays. For example, to scale daylight to half intensity after baking, evaluate each texel in linear space.

```rust
fn dim_daylight(map: &pentimento_renderer::BakedLightmap, texel: usize) -> [f32; 3] {
    let mut rgb = [0.; 3];
    for group in map.light_groups() {
        let gain = if group.name == "daylight" { 0.5 } else { 1.0 };
        for (c, value) in rgb.iter_mut().enumerate() {
            *value += gain * (group.direct[texel][c] + group.indirect[texel][c]);
        }
    }
    rgb
}
```

With every gain set to one, the sum reproduces the ordinary RGB within floating-point error. Use the adjusted sum in place of that RGB before multiplying by albedo. The optional directional coefficients describe the original combined lighting. They cannot track individual gain changes. Ambient visibility and bent normals are independent of lighting.

Group names accept 1–48 ASCII letters, digits, underscores and hyphens. The source names and `other` are reserved. Each group adds 24 bytes per texel before compression. A grouped bake accepts up to 1,024 analytic lamps and 32 output groups, including automatic groups. Width times height times group count must stay within 16,777,216. For example, a 2048 × 2048 atlas supports four groups. The worker also enforces its own image and encoded file size limits.

## Check the result

* Compare two seeds at the same settings. Noise that changes between seeds usually calls for more samples. Small, bright emitters can need many paths because the receiver samples incoming radiance over the hemisphere.
* Inspect coverage before diagnosing lighting seams. Check UV orientation, chart spacing and the game's secondary UV assignment. Check that normals face the intended side.
* Move an opaque blocker between the light and the square. A fully occluded receiver in a black environment should bake black with zero extra bounces.
* Repeat the bake after changing geometry, light placement, emissive surfaces or receiver normals. Other surfaces' materials affect indirect light. Changing receiver albedo alone does not tint its stored incident light, though it can affect later interreflections.

The bake excludes camera-only canvases, display effects and the primary background. It stores diffuse lighting per texel, with optional directional coefficients. View-dependent highlights remain a runtime shading task.
