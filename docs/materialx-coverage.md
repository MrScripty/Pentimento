# MaterialX graph coverage

Pentimento compiles connected MaterialX 1.38 and 1.39 graphs. It evaluates surfaces at ray intersections and resolves static displacement, lights and homogeneous volumes at binding time. The worker and the Rust API use the same compiler. The MaterialX SDK is needed only to reproduce the independent document checks below.

## Reproduce the checks

Use a Python environment with the `MaterialX==1.39.4` package and its standard libraries. From the repository root, run the focused Rust tests, build the worker, then run the [coverage probe](../tests/agent/materialx_coverage.py). Choose a new output directory for each run.

```sh
cargo +1.99.1 test --locked --offline --profile ci -p pentimento-renderer --lib materialx
cargo +1.99.1 build --locked --offline --profile ci -p pentimento-renderer --bin pentimento-render-agent
python3 tests/agent/materialx_coverage.py target/ci/pentimento-render-agent \
  --output /tmp/pentimento-materialx-check --minimum 689
```

The probe writes the XML fixtures and `results.tsv` with one row per definition, style and output port. It round-trips each fixture through the SDK, checks document validity and verifies overload resolution. It then loads the XML into a scene in the worker and requests a one-sample, 1×1 CPU render with finite mean RGBA. Numeric results connect to an unlit surface through a suitable adapter. Matrices connect through a determinant. Each scalar output of a multi-output node is exercised separately.

For ordinary value nodes the explicit form supplies the SDK definition name and declared literal defaults. Resource, displacement, light and volume probes supply nonzero test values. Geometric defaults stay implicit and file inputs use a bound 1×1 texture. The compact form omits uniform and string controls where possible, removes the definition name when the SDK still selects the intended overload, and specifies object-to-world transforms. A definition passes a form only when every probed output passes that form.

| MaterialX 1.39.4 `stdlib_defs.mtlx` result | Definitions |
| --- | ---: |
| Both forms passed | 686 |
| Only compact passed | 3 |
| Both forms rejected | 0 |
| No output adapter | 0 |
| Total | 689 |

**689 of 689 standard-library definitions passed at least one form.** On 1 January 2027 the probe also passed all 674 definitions of MaterialX 1.39.3 from Blender 5.0. This measures document acceptance and render execution. A finite sample cannot establish numerical equivalence to an SDK shader or support for every input combination. Many defaults are zero or identity. The [typed graph tests](../crates/renderer/src/materialx/tests/typed.rs) check selected non-default values, connections, failures and arithmetic results independently. On the GPU every node has a formula of its own. A [test](../crates/renderer/src/materialx/card/tests.rs) compares all intermediate values of 353 graphs with the CPU at 96 places in two working spaces.

- `transformpoint`, `transformvector` and `transformnormal` require explicit `object` or `world` spaces. The SDK's empty literal defaults are rejected.
- The six string and filename definitions use a second, two-texel red and green image. Each graph must select the right filename and nearest filtering at U = 0.4. The worker must report opaque red within 0.00001 per channel. The uniform-property probes exercise the default in explicit form and a property override in compact form.
- The displacement `dot` and `mix` definitions use an unlit shader that emits the displaced world-space Z in its red channel. The original triangle is at Z = 0. The probe requires red values of 0.5 and 0.75 respectively, within 0.00001. Both scalar and vector `displacement` constructors from `pbrlib` also pass this check separately at Z = 0.5.
- The volume `dot`, `mix` and `volumematerial` fixtures render a closed, one-metre slab against a white environment. The red, green and blue channels must match Beer–Lambert transmission to within 0.00005 per channel. The `volume` constructor from `pbrlib` passes the same check.
- The light `dot` fixture illuminates a white triangle. Its output must match the built-in directional light. The point, spot and directional definitions from the SDK hardware lighting library and the PBR `light` constructor also pass comparisons against calibrated built-in lamps. Absolute tolerance is 0.0004 for a one-degree field of view. These comparisons exercise the CPU integrator.
- All seven additional surface definitions from outside `stdlib_defs.mtlx` pass with default ports. These include Standard Surface 1.0.0 and 1.0.1, OpenPBR 1.1, glTF PBR 2.0.1, USD Preview Surface 2.6, Disney Principled and generic `surface`.
- Two connected graphs also pass numerical checks under a directional lamp at normal incidence. The Disney material uses linked base color and specular level, partial metallic, tint and IOR 2.0. Its pixel must match a native material with independently computed dielectric reflectance. The generic surface combines zero-roughness Oren–Nayar and a uniform emitter. Its pixel must match the analytic sum of weighted albedo and emission at irradiance π. Both comparisons allow an absolute difference of 0.00001 per channel.

## Surface semantics

The lit terminals lower to the surface model of Pentimento. Reflectance is bounded to [0, 1]. Signed HDR emission is preserved. Opacity is scalar coverage, with colored Standard Surface opacity reduced to luminance. An input that is not listed must keep the literal default of its definition. Otherwise the graph is refused with the name of the input.

| Terminal | Supported controls and limits |
| --- | --- |
| Standard Surface | Base and its roughness, metalness, specular weight, color, roughness, IOR, anisotropy and rotation, tangent, transmission with tint and dispersion, subsurface weight, color, radius and scale, sheen, coat with color, roughness and its effect on what it covers, thin film, normal, emission and opacity. |
| OpenPBR | Base and its roughness, metalness, specular with anisotropy and tangent, transmission with tint and dispersion, subsurface weight, color and radius, fuzz, coat with color, roughness, IOR and darkening, thin film, emission, normal and opacity. |
| glTF PBR | Metallic and roughness, base color, specular and IOR, transmission with dispersion, sheen, clearcoat, iridescence, anisotropy with rotation and tangent, occlusion, normal, emission and opaque, mask or blend alpha. No volume attenuation. |
| USD Preview Surface | Metallic workflow, diffuse color, roughness, IOR, clearcoat, occlusion, emission, opacity and threshold, signed tangent normal. No specular workflow or displacement. |
| Disney Principled | Base color, metallic, roughness, specular level and tint, clearcoat and gloss. Uses Burley diffuse. Isotropic, opaque materials only. No sheen or subsurface lobe. |
| Generic `surface` | Optional BSDF, optional uniform EDF graph and scalar opacity. Omitting both closures produces opaque black by default. No thin walls. |
| Unlit and numeric surface conversions | Emission, emission color and opacity. Four-channel conversions use the fourth component for coverage. A shader `dot` passes through any supported surface. A shader `mix` combines any two surfaces. |

See the [surface parsers](../crates/renderer/src/materialx/graph/surfaces.rs) and [Standard Surface inputs](../crates/renderer/src/materialx/graph.rs) for the accepted port names and defaults.

### Disney Principled and generic surfaces

Disney Principled uses `0.08 × specular × mix(white, baseColor, specularTint)` for dielectric reflectance at normal incidence. Changing `ior` has no effect on opaque reflection. The SDK uses that port for a separate smooth transmission lobe. Pentimento rejects nonzero `specTrans`. Clearcoat roughness is `1 − clearcoatGloss`. Metallic blending, the grazing response and coat attenuation use Pentimento’s shared energy model. This mapping does not reproduce every angle of the SDK reference implementation.

Surfaces that do not fit one surface model stay apart. At each place one of up to 16 is chosen by chance and counted for the others, so a mixture costs noise instead of time. The upper part of a `layer` takes from the lower part what it reflects, which depends on the direction of view alone. Two reflections that are layered therefore do not see each other's light a second time. Glass can be mixed with other surfaces on the same solid.

A generic surface can combine emission and reflection at the same intersection. This example puts a reflective dielectric over a rough diffuse layer and adds a red glow.

```xml
<materialx version="1.39">
  <burley_diffuse_bsdf name="paint" type="BSDF">
    <input name="color" type="color3" value="0.6,0.1,0.05"/>
    <input name="roughness" type="float" value="0.7"/>
  </burley_diffuse_bsdf>
  <dielectric_bsdf name="varnish" type="BSDF">
    <input name="roughness" type="vector2" value="0.09,0.09"/>
  </dielectric_bsdf>
  <layer name="finish" type="BSDF">
    <input name="top" type="BSDF" nodename="varnish"/>
    <input name="base" type="BSDF" nodename="paint"/>
  </layer>
  <uniform_edf name="glow" type="EDF">
    <input name="color" type="color3" value="0.1,0,0"/>
  </uniform_edf>
  <surface name="result" type="surfaceshader">
    <input name="bsdf" type="BSDF" nodename="finish"/>
    <input name="edf" type="EDF" nodename="glow"/>
  </surface>
</materialx>
```

- **Bodies.** `oren_nayar_diffuse_bsdf` with or without energy compensation, `burley_diffuse_bsdf`, `translucent_bsdf` and `subsurface_bsdf` without scattering anisotropy.
- **Highlights.** `dielectric_bsdf` that reflects (`R`), transmits (`T`) or does both (`RT`), `conductor_bsdf` and reflecting `generalized_schlick_bsdf` with `color0`, white `color82` and `color90` and exponent 5. All take a weight, two different roughness values, a tangent and a thin film. Alpha 0.09 corresponds to perceptual roughness 0.3.
- **Fibers.** `sheen_bsdf` with the models of Conty and Kulla or of Zeltner and others.
- **Combinations.** `layer`, `mix`, `add` and `multiply` combine all of these, each with its own normal. Glass that transmits can't be the upper part of a `layer`.
- `uniform_edf` takes a color. Its `add`, `multiply` and `mix` nodes can depend on the hit position, UV and textures in surface graphs. See the [closure tests](../crates/renderer/src/materialx/tests/closures.rs) for numerical and rejection cases.

## Analytic lights

Compile `MaterialXLight::parse(xml, name)` or `MaterialXLight::with_bindings(xml, name, images, properties)` and add the result to `Light::MaterialX`. In a worker `load` request, add `materialx_lights` beside `lights`. Each entry accepts the XML document, an optional terminal name, optional typed properties and an optional `shadows` flag that defaults to true. The following binding fragment adds a light that shines down the negative Z axis.

```json
{
  "materialx_lights": [{
    "name": "key",
    "xml": "<materialx version='1.39'><directional_light name='key' type='lightshader'><input name='direction' type='vector3' value='0,0,-1'/><input name='color' type='color3' value='1,0.85,0.65'/><input name='intensity' type='float' value='2'/></directional_light></materialx>"
  }]
}
```

`directional_light`, `point_light` and `spot_light` follow the SDK hardware lighting library. Directions point out of the lamp. A local light divides color times intensity by `(1 + distance)^decay_rate`, with a default rate of 2. For spots, supply cosine cutoffs in the range −1 through 1, with `inner_angle` greater than or equal to `outer_angle`. The implementation interpolates smoothly between them. These conventions differ from the worker's native spot light, which accepts radians.

The generic PBR `light` terminal accepts a uniform emission distribution function (EDF), intensity and exposure in stops. Pentimento hosts it as an isotropic point source at the origin or at the `pentimento:position` vector3 property. Its irradiance is `EDF × intensity × 2^exposure / distance²`. Light color operations use linear Rec.709. The renderer converts sampled irradiance into the working space.

## Homogeneous volumes

Use `volumematerial` in the same object binding as a surface material. A `volume` node may connect a volume distribution function (VDF), an EDF, or both. The boundary has no surface coverage. The example below gives a one-metre red-channel transmission of about 0.61.

```xml
<materialx version="1.39">
  <absorption_vdf name="absorb" type="VDF">
    <input name="absorption" type="vector3" value="0.5,0.2,0.1"/>
  </absorption_vdf>
  <volume name="fog" type="volumeshader">
    <input name="vdf" type="VDF" nodename="absorb"/>
  </volume>
  <volumematerial name="mist" type="material">
    <input name="volumeshader" type="volumeshader" nodename="fog"/>
  </volumematerial>
</materialx>
```

- `absorption_vdf` and `anisotropic_vdf` supply nonnegative absorption and scattering coefficients per metre as three raw working-space channels. Anisotropy must be strictly between −1 and 1. `uniform_edf` supplies color-managed emission. VDF and uniform EDF graphs accept addition, scaling and mixing. Mixing different scattering phase functions is rejected. A volume `mix` interpolates the coefficients and emission.
- Use closed, consistently wound convex meshes with disjoint bounds. Up to 16 boundaries and 4,096 boundary triangles in total are supported. Transport integrates homogeneous extinction and emission and samples single scattering. Heterogeneous fields, multiple scattering and combined surface and volume closures are unsupported.
- Light and volume terminals both accept `dot` connections. Their upstream numerical graphs can use uniform properties and explicit image coordinates. They reject geometry-dependent inputs and the render clock. Bind `pentimento:frame` for an explicit static frame. Measured and directional EDFs are unsupported.

See the [light and medium tests](../crates/renderer/src/materialx/tests/transport.rs) for numerical examples and rejected inputs.

## Material displacement

A `surfacematerial` can connect a `displacementshader` alongside its `surfaceshader`. Bind the material by name to include both graphs. Selecting only the surface terminal skips the displacement entry. The following example raises a surface by 0.025 world units.

```xml
<materialx version="1.39">
  <standard_surface name="paint" type="surfaceshader"/>
  <displacement name="raise" type="displacementshader">
    <input name="displacement" type="float" value="0.25"/>
    <input name="scale" type="float" value="0.1"/>
  </displacement>
  <surfacematerial name="raised_paint" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="paint"/>
    <input name="displacementshader" type="displacementshader" nodename="raise"/>
  </surfacematerial>
</materialx>
```

The displacement graph runs at the original triangle corners when materials are bound. A scalar moves along the shading normal. A vector uses the unit UV tangent, bitangent and shading normal in world space. Nonzero tangent or bitangent offsets require non-degenerate UVs. The `scale` port multiplies the offset. `dot` forwards a displacement and `mix` blends two displacements. Shared vertices average their incident offsets and supplied normals rotate with the change in area-weighted geometric normal.

**Supply a tessellated mesh for fine displacement.** The renderer keeps the input triangle count, indexing, vertex colors and UV coordinates. There is no automatic subdivision or adaptive tessellation. Split seams with different offsets can separate. The displacement graph must be static. Bind `pentimento:frame` and reapply materials for a new frame. A `time` node is rejected in the displacement graph and remains available to the surface shader.

Changes rebuild the affected mesh acceleration structures, scene hierarchy and emitter areas. All ways of rendering and baking share the prepared geometry. The GPU receives a new copy with the next job. Rebinding starts from the original mesh, clearing the binding restores it and failed updates retain the last good geometry. Regenerate atlas layouts for changed texel density. Include displacement bindings in progressive checkpoint scene keys.

The [displacement tests](../crates/renderer/src/materialx/tests/displacement.rs) check geometry, normals, progressive output, replacement, rollback and restoration. With a hardware adapter, run the additional GPU test. Set `WGPU_ADAPTER_NAME` to select an adapter by name.

```sh
cargo +1.99.1 test --locked --offline --profile ci -p pentimento-renderer --lib   materialx::tests::displacement::gpu_reuploads_displaced_geometry_and_restores_originals   -- --ignored --exact --nocapture
```

## Spatial filters

- `blur` accepts constant fields and direct image samples, including tiled images. Other graphs feeding the filter are rejected. The bounded 7×7 kernel uses actual texel spacing from the sampled image or UDIM tile. Size ranges from 0 for the original sample to 1 for a three-texel radius, with values clamped to that interval. The box filter uses equal weights and the Gaussian filter uses a separable binomial kernel. This is a renderer-specific implementation. The SDK 1.39.4 standard nodegraph for blur is a pass-through.
- `heighttonormal` takes finite differences on the hit triangle, accounting for changes in texture coordinates and height. Direct image inputs guide the spacing using the finest contributing texel. Procedural fields use a small barycentric offset. The resulting tangent normal has the MaterialX 1/16 slope scale. `bump` additionally applies the requested strength and transforms into the shading frame. A surface may use one such derivative operation to bound work and scratch memory. There are no raster screen-space derivatives.
- `hextiledimage` and `hextilednormalmap` sample three randomized sites on a triangular lattice. The image variant supports luminance-weighted blending and separate alpha. The normal variant rotates the tangent basis and blends surface gradients. Samples use bilinear filtering at the supplied resolution without mipmapping or anisotropic filtering.

## Data and execution limits

The [node compiler](../crates/renderer/src/materialx/nodes.rs) covers numeric arithmetic, boolean logic, integer operations, comparisons, ten-way switches, channel operations, colors, matrices, UV and geometry inputs, image sampling and procedural patterns. Integer add and subtract wrap at signed 32-bit boundaries. Matrix operations use MaterialX row-vector order. Singular inverse results and nonfinite arithmetic components become zero. Noise uses a point-sampled gradient lattice with Jenkins lookup3 and up to 16 octaves. Filtering, precision and procedural values can differ from other backends.

Pass per-object geometry properties to `MaterialX::with_bindings` or add `properties` to the worker's material binding. For example, this binding fragment supplies a tint and an application frame.

```json
{
  "properties": {
    "paint": {"type": "color3", "value": [0.8, 0.2, 0.1]},
    "pentimento:frame": {"type": "float", "value": 12.5}
  }
}
```

`constant`, `dot` and `geompropvalueuniform` can supply a uniform `string` or `filename` to another node. The latter reads a matching string or filename property, falling back to its default input when absent. The worker syntax for a filename property is `{"type":"filename","value":"paint.png"}`. A filename can select only explicitly supplied image keys.

`geompropvalue` reads a matching property or evaluates its own default input when absent. Supported property types are `boolean`, `integer`, `float`, `vector2`, `vector3`, `vector4`, `color3` and `color4`. RGB values are linear Rec.709. Alpha and vectors are raw data. The `frame` node reads the reserved float property `pentimento:frame` and defaults to 1. The `time` node independently reads render time in seconds.

Only geometry set zero is available. Static images resolve through explicit keys, including concrete UDIM tiles. Missing tiles use the default input. At least one matching tile must be bound. See [renderer color and texture settings](renderer.md#materialx). The compiler opens no files and rejects external includes, executable implementations and heterogeneous volumes. Local nodegraph definitions can use typed interface bindings and literal defaults. Multi-output definitions support named scalar, integer, boolean, vector and color results. Shared branches within one instance are compiled once. Unused output branches are skipped. Limits are 4 MiB of XML, 16,384 XML nodes, 16 nested definitions, 32 aliases per port, 1,024 expanded nodes across both programs and 512 registers per program. Each matrix occupies four registers.
