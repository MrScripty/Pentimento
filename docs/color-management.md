# Color management in Pentimento

Use a tagged source image and a linear EXR for exchange with another application. Pentimento uses [ACEScg](https://docs.acescentral.com/encodings/acescg/) for wide-gamut processing and for path tracing saved projects by default. Choosing a display curve affects the preview and PNG. It does not change the imported pixels or the scene-linear EXR.

## Bring in color

The [input reader](../crates/color/src/input.rs) interprets the source before filtering or shading. Its conversions use RGB primaries and the source white point, with Bradford adaptation derived from [Crispen](../THIRD_PARTY_NOTICES.md). When the same file supplies both color and material data, the data slot reads the original channel values. Alpha is always linear.

| Input | Interpretation |
| --- | --- |
| Base color and emissive maps, projector slides | Use embedded color information. Untagged integer color uses sRGB. Untagged floating-point color uses linear Rec.709. |
| [PNG](https://www.w3.org/TR/png-3/) | In order of priority, use full-range RGB cICP, embedded RGB ICC, sRGB, or the declared gamma and chromaticities. Unspecified primaries default to Rec.709 and an unspecified transfer defaults to sRGB. PQ maps 203 cd/m² to 1. HLG uses the inverse scene transfer function. |
| JPEG, WebP and BMP | Use supported embedded RGB ICC profiles. Profiles larger than 4 MiB or in other color models are rejected. A failed profile conversion reports an error. |
| [OpenEXR](https://openexr.com/en/latest/TechnicalIntroduction.html) and Radiance HDR | EXR uses file chromaticities when present. Untagged EXR and HDR use linear Rec.709. EXR color textures assume associated alpha and are converted to straight samples for shading. Panoramas use RGB radiance. |
| Normals, metalness, roughness, occlusion, height and masks | Skip transfer functions and gamut conversions. Existing channel packing and numeric precision still apply. |
| MaterialX | A color space specified by the graph takes precedence. Unlabeled color nodes use the file profile or the inline texture encoding. Untagged file inputs and unlabeled color literals default to linear Rec.709. Mark untagged sRGB images with `srgb_texture`. Use `raw` for numeric color channels. |

## Check or override a texture

These are [project agent](agent-api.md) commands for a mesh with UVs. Put each object in the `command` field of a request. Omit `source_space` for automatic interpretation. Set it only when assigning a base color or emissive file whose encoding you know.

```json
{"op":"edit","edits":[{"op":"texture","id":"1","slot":"base_color","path":"/assets/fabric.png","source_space":"display-p3"}]}
```

```json
{"op":"sample_texture","id":"1","slot":"base_color","uv0":[0.5,0.5],"output_space":"acescg"}
```

The source options are `srgb`, `lin_rec709`, `display-p3`, `lin_p3`, `adobergb`, `lin_adobergb`, `rec2020`, `lin_rec2020`, `acescg` and `aces2065-1`. Here `rec2020` uses a BT.709 transfer function. For a pure Display P3 red expect approximately [0.7358, 0.0472, 0.0036] in ACEScg. The default sample space is linear Rec.709, where the same red is approximately [1.225, −0.042, −0.020]. Keep those signed values when moving data between tools.

Use `inspect` to check `bits_per_channel` and `srgb` on the object's stored textures. Sampling reads the original texture before tint or paint. To export the finished painted color and accompanying data maps, use an existing folder and request linear output.

```json
{"op":"export_images","id":"1","folder":"/shots/paint","output_space":"acescg"}
```

This writes the color as a 32-bit float EXR with premultiplied alpha and chromaticities. Data maps remain PNG. Omit `output_space` for an sRGB color PNG. Exporting over existing files requires explicit approval via `replace`.

## Render and composite

```sh
pentimento-render studio.pentimento shot.exr --passes --output-space acescg
```

Project renders use ACEScg for color multiplication, illumination and transport. Select `--working-space rec709` for legacy transport. Linear output defaults to `rec709`. Choose `acescg` for AP1 or `aces2065-1` for AP0. EXR beauty with passes uses 32-bit floats. The compact EXR uses half floats. See [render controls](renderer.md#color-management) for display settings.

The [standalone worker](render-agent.md) and Rust `Renderer::new` retain their linear Rec.709 default for inline scenes. Choose `working_space` on load and `job.output_space` independently. Supply signed linear AP1 texture pixels via `acescg` or use `MaterialImage::from_file` and `MaterialX::with_managed_images` in Rust.

## Precision and display limits

* Original sRGB8 textures can keep their exact bytes. The editor stores wide or high-precision color maps as signed linear Rec.709 half floats so Bevy can sample them directly. This preserves values outside the display gamut with half-float rounding. Imports outside the finite half-float range are rejected. Editable paint operations are limited to that range. Brushes and legacy layer modes still use bounded linear Rec.709.
* New panoramas and managed projector slides retain 32-bit ACEScg values at their project resolution. The existing resolution limits still apply. Viewport lighting uses half floats. Existing projects can still read legacy packed pixels. Use a current build when reopening a project with the new formats.
* The viewport and color PNGs target sRGB. Display previews, PNG textures and conventional model exports can clip extended values. For an exact studio display transform or monitor profile, use the linear EXR with a configured downstream viewer. Pentimento does not load an OCIO configuration or implement a full ACES display pipeline.
