# Bounded MaterialX volumes

Assign a homogeneous medium to a closed mesh in a native render. Its faces mark the space occupied by the medium. Cameras and lights can be inside or outside. A separate surface mesh can sit inside the volume.

## Bind a medium

Save this example as `fog.mtlx`. It describes a forward-scattering fog with a small emissive component.

```xml
<materialx version="1.39">
  <anisotropic_vdf name="fog" type="VDF">
    <input name="absorption" type="vector3" value="0.3,0.3,0.3"/>
    <input name="scattering" type="vector3" value="0.5,0.5,0.5"/>
    <input name="anisotropy" type="float" value="0.4"/>
  </anisotropic_vdf>
  <uniform_edf name="glow" type="EDF">
    <input name="color" type="color3" value="0.02,0.01,0"/>
  </uniform_edf>
  <volume name="medium" type="volumeshader">
    <input name="vdf" type="VDF" nodename="fog"/>
    <input name="edf" type="EDF" nodename="glow"/>
  </volume>
  <volumematerial name="m" type="material">
    <input name="volumeshader" type="volumeshader" nodename="medium"/>
  </volumematerial>
</materialx>
```

With the closed mesh already in the scene as object 7, bind the material before rendering or building a bake atlas.

```rust
use pentimento_renderer::{MaterialX, Renderer};

fn assign_fog(renderer: &mut Renderer, xml: &str) -> Result<(), String> {
    let fog = MaterialX::parse(xml, Some("m"))?;
    renderer.set_materials([(7, fog)].into())
}
```

`set_materials` replaces the entire assignment map. Include any other assignments to keep them. A failed binding leaves the previous scene intact.

- Use a single consistently wound, **closed convex mesh** per volume. Exact duplicate positions at UV seams are welded. Either winding direction and mirrored transforms work. Avoid degenerate triangles and gaps.
- The scene can contain up to 16 such meshes with 4,096 boundary triangles in total. Their world-space axis-aligned bounding boxes must have disjoint interiors. This conservative check can reject two separate rotated shapes. Nested and overlapping volumes are unsupported.
- The boundary has no visible surface, shadow opacity, surface ID or depth. A pure volume requires no UVs. There is no combined surface and volume material on the same mesh.
- Coefficients must be spatially uniform, finite and nonnegative. Use `absorption_vdf` for absorption alone. The `anisotropic_vdf` anisotropy parameter is strictly between −1 and 1. Zero gives isotropic scattering, positive values favor forward scattering and negative values favor backscattering.
- Absorption and scattering are per unit of world distance, typically per metre. Their `vector3` components refer to the renderer's three working channels. The EDF `color3` is converted to the working space and supplies emission per unit distance. A larger object with the same coefficients is optically thicker.

## What is integrated

For a distance `d` in a homogeneous medium with extinction `s = absorption + scattering`, each channel transmits `T = exp(-s d)`. A uniform emission coefficient `j` adds `j (1 − T) / s`, with limit `j d` at zero extinction. For example, the one-unit fog above transmits about 44.93% of a background beam before adding glow and scattered light.

The renderer integrates these terms analytically in front-to-back order along camera and continued surface rays. Connections to lamps, emissive triangles and the environment also account for extinction. A lamp with surface shadows disabled still undergoes extinction.

Single scattering samples one location per intersected scattering volume on each path segment. At that location the integrator samples each analytic light and one Henyey–Greenstein direction for the environment, visible emitters and medium glow. Small emissive meshes and sharp environment highlights may require more samples. The model omits repeated scattering in the medium and illumination of the medium through indirect surface paths. This can make dense bright clouds too dark. Heterogeneous density fields, VDB grids and time-varying medium coefficients are unsupported. A custom global lighting haze is composited separately from bounded media.

The CPU and hybrid GPU share this integration code. The hybrid renderer uses CPU visibility when a GPU ray encounters a volume boundary first. Fully GPU-resident modes reject MaterialX assignments.

## Output and baking

A transparent background retains medium emission and scattered RGB. Alpha approximates colored extinction with one minus the luminance of transmittance. An emissive vacuum can add RGB with zero alpha. For strongly tinted extinction, render against the final background to retain channel-specific transmission.

In frame lightmaps, `LightMix.volume` controls scattering when the first event is in a medium. Camera-segment scattering goes to the source's `volume.direct` contribution. The `volume.indirect` slot is reserved for paths with additional interactions after a first medium event and remains zero with this single-scatter estimator. Scattering after a surface bounce follows the first surface lobe. Visible self-emission remains part of the emission source, independent of the scattering control.

UV bakes include attenuation and visible emission at zero bounces. Enable at least one bounce to include scattered illumination in the indirect contribution. Volume boundaries cannot receive a surface bake. Automatic atlas selection skips them. Ambient occlusion and bent normals measure geometry only.

## Checks

The integration suite checks a mirrored slab from both sides and from inside, the forward beam solution for three anisotropies, source mixing, bake transmission and invalid bindings. The ignored test compares a small CPU frame with the hybrid GPU on a machine with an adapter.

```sh
cargo +1.99.1 test --locked --offline --profile ci -j 4 -p pentimento-renderer --test volume
cargo +1.99.1 test --locked --offline --profile ci -j 4 -p pentimento-renderer --test volume -- --ignored
```
