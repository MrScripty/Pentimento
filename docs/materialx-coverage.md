# MaterialX graph coverage

Pentimento compiles connected MaterialX 1.38 and 1.39 surfaces into a bounded program evaluated at ray intersections. The worker and the Rust API use the same compiler. The MaterialX SDK is needed only to reproduce the independent document checks below.

## Reproduce the checks

Use a Python environment with the `MaterialX==1.39.4` package and its standard libraries. From the repository root, run the focused Rust tests, build the worker, then run the [coverage probe](../tests/agent/materialx_coverage.py). Choose a new output directory for each run.

```sh
cargo +1.99.1 test --locked --offline --profile ci -p pentimento-renderer --lib materialx
cargo +1.99.1 build --locked --offline --profile ci -p pentimento-renderer --bin pentimento-render-agent
python3 tests/agent/materialx_coverage.py target/ci/pentimento-render-agent \
  --output /tmp/pentimento-materialx-check --minimum 685
```

The probe writes the XML fixtures and `results.tsv` with one row per definition, style and output port. It round-trips each fixture through the SDK, checks document validity and verifies overload resolution. It then loads the XML onto a triangle in the worker and requests a one-sample, 1×1 CPU render with finite mean RGBA. Numeric results connect to an unlit surface through a suitable adapter. Matrices connect through a determinant. Each scalar output of a multi-output node is exercised separately.

The explicit form supplies the SDK definition name and declared literal defaults. Geometric defaults stay implicit and file inputs use a bound 1×1 texture. The compact form omits uniform and string controls where possible, removes the definition name when the SDK still selects the intended overload, and specifies object-to-world transforms. A definition passes a form only when every probed output passes that form.

| MaterialX 1.39.4 `stdlib_defs.mtlx` result | Definitions |
| --- | ---: |
| Both forms passed | 682 |
| Only compact passed | 3 |
| Both forms rejected | 0 |
| No output adapter | 4 |
| Total | 689 |

**685 of 685 tested definitions passed at least one form.** This measures document acceptance and render execution. A finite sample cannot establish numerical equivalence to an SDK shader, support for every input combination, or GPU parity. Many defaults are zero or identity. The [typed graph tests](../crates/renderer/src/materialx/tests/typed.rs) check selected non-default values, connections, failures and arithmetic results independently.

- `transformpoint`, `transformvector` and `transformnormal` require explicit `object` or `world` spaces. The SDK's empty literal defaults are rejected.
- The six string and filename definitions use a second, two-texel red and green image. Each graph must select the right filename and nearest filtering at U = 0.4. The worker must report opaque red within 0.00001 per channel. The uniform-property probes exercise the default in explicit form and a property override in compact form.
- The displacement `dot` and `mix` definitions use an unlit shader that emits the displaced world-space Z in its red channel. The original triangle is at Z = 0. The probe requires red values of 0.5 and 0.75 respectively, within 0.00001. Both scalar and vector `displacement` constructors from `pbrlib` also pass this check separately at Z = 0.5.
- The probe skips two volume shader definitions, one light shader definition and one volume material definition.
- Seven additional surface definitions from outside `stdlib_defs.mtlx` are checked separately with default ports. Standard Surface 1.0.0 and 1.0.1, OpenPBR 1.1, glTF PBR 2.0.1 and USD Preview Surface 2.6 pass. Disney Principled and generic `surface` are rejected.

## Surface semantics

The lit terminals lower to Pentimento's common layered BSDF. Reflectance is bounded to [0, 1]. Signed HDR emission is preserved. Opacity is scalar coverage, with colored Standard Surface opacity reduced to luminance. Unsupported controls can appear only when the compiler explicitly recognizes their literal defaults.

| Terminal | Supported controls and limits |
| --- | --- |
| Standard Surface | Base weight and color, metalness, specular weight, color, roughness and IOR, transmission and its tint, coat weight and roughness, sheen weight, normal, emission and opacity. Isotropic surfaces only. |
| OpenPBR | Base, metalness, isotropic specular, tinted transmission, coat including base darkening, fuzz weight via sheen, emission, geometry normal and opacity. No thin walls, dispersion, thin film or subsurface lobe. |
| glTF PBR | Metallic and roughness, base color, specular and IOR, transmission, clearcoat, occlusion, normal, emission and opaque, mask or blend alpha. No non-default sheen, iridescence, anisotropy or volume attenuation. |
| USD Preview Surface | Metallic workflow, diffuse color, roughness, IOR, clearcoat, occlusion, emission, opacity and threshold, signed tangent normal. No specular workflow or displacement. |
| Unlit and numeric surface conversions | Emission, emission color and opacity. Four-channel conversions use the fourth component for coverage. A shader `dot` passes through any supported surface. A shader `mix` combines two unlit surfaces by interpolating premultiplied radiance and coverage. Lit closure mixes are rejected. |

See the [surface parsers](../crates/renderer/src/materialx/graph/surfaces.rs) and [Standard Surface inputs](../crates/renderer/src/materialx/graph.rs) for the accepted port names and defaults.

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

Changes rebuild the affected mesh acceleration structures, scene hierarchy and emitter areas. CPU, progressive CPU, hybrid GPU rendering and lightmap baking share the prepared geometry. Hybrid GPU jobs upload the new hierarchy on demand. Rebinding starts from the original mesh, clearing the binding restores it and failed updates retain the last good geometry. Regenerate atlas layouts for changed texel density. Include displacement bindings in progressive checkpoint scene keys.

The [displacement tests](../crates/renderer/src/materialx/tests/displacement.rs) check geometry, normals, progressive output, replacement, rollback and restoration. With a hardware adapter, run the additional hybrid GPU test. Set `WGPU_ADAPTER_NAME` to select an adapter by name.

```sh
cargo +1.99.1 test --locked --offline --profile ci -p pentimento-renderer --lib   materialx::tests::displacement::hybrid_reuploads_displaced_geometry_and_restores_originals   -- --ignored --exact --nocapture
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

Only geometry set zero is available. Static images resolve through explicit keys, including concrete UDIM tiles. Missing tiles use the default input. At least one matching tile must be bound. See [renderer color and texture settings](renderer.md#materialx). The compiler opens no files and rejects external includes, executable implementations, custom BSDF closures and volumes. Local nodegraph definitions can use typed interface bindings and literal defaults. Multi-output definitions support named scalar, integer, boolean, vector and color results. Shared branches within one instance are compiled once. Unused output branches are skipped. Limits are 4 MiB of XML, 16,384 XML nodes, 16 nested definitions, 32 aliases per port, 1,024 expanded nodes across both programs and 512 registers per program. Each matrix occupies four registers.
