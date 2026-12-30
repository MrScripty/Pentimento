# Baking diffuse lightmaps

Bake the light reaching one mesh into its UV layout with the [standalone renderer](../crates/renderer/README.md) or the [render agent](render-agent.md). This is a native CPU operation. It works without a camera or display.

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
| `output_space` | `rec709` | Linear `rec709`, `acescg` or `aces2065-1` output. The renderer retains its prepared working space. |

## Prepare UVs for a game

Use a unique layout in the unit square. Overlaps, zero-area UV triangles, degenerate geometry and out-of-range coordinates cause an error. Edges and corners can touch. For tiled material UVs, supply a separate layout in `settings.uvs`. It contains one pair per **index**, allowing seams at shared vertices. The example square's equivalent secondary layout is `[[0,0],[1,0],[1,1],[0,0],[1,1],[0,1]]`. The original UVs still drive material textures and normal maps.

Leave enough space between charts for padding on both sides and the mip levels used by the game. The baker clips each triangle to each touched texel. A tiny island is covered even if no texel center falls inside it. Distinct islands in the same texel share its samples in proportion to covered area. Separate those islands or increase resolution if they need different lighting.

The EXR contains 32-bit `R`, `G`, `B` and `coverage` channels with tagged chromaticities. Import RGB as linear data, converting its primaries to the game's working space. Keep RGB in the gutters when generating mipmaps. Coverage is the fraction of a texel inside a chart and stays zero in the gutters. Multiplying by it would destroy that padding. Apply exposure and the display transform after shading.

## Check the result

* Compare two seeds at the same settings. Noise that changes between seeds usually calls for more samples. Small, bright emitters can need many paths because the receiver samples incoming radiance with a cosine-weighted hemisphere.
* Inspect coverage before diagnosing lighting seams. Check UV orientation, chart spacing and the game's secondary UV assignment. Check that normals face the intended side.
* Move an opaque blocker between the light and the square. A fully occluded receiver in a black environment should bake black with zero extra bounces.
* Repeat the bake after changing geometry, light placement, emissive surfaces or receiver normals. Other surfaces' materials affect indirect light. Changing receiver albedo alone does not tint its stored incident light, though it can affect later interreflections.

The bake excludes camera-only canvases, display effects and the primary background. It stores one diffuse lighting value per texel. It does not store view-dependent highlights, directional coefficients or a separate direct-light pass. UV generation, chart packing and game-engine material setup remain external.
