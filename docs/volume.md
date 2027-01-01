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
- The scene can contain up to 16 such meshes with 4,096 boundary triangles in total. They may overlap and lie in each other.
- The boundary has no visible surface, shadow opacity, surface ID or depth. A pure volume requires no UVs. There is no combined surface and volume material on the same mesh.
- Coefficients must be finite and nonnegative. A graph has one value of each for the whole mesh. `Mesh::density` scales them from cell to cell. Use `absorption_vdf` for absorption alone. The `anisotropic_vdf` anisotropy parameter is strictly between −1 and 1. Zero gives isotropic scattering, positive values favor forward scattering and negative values favor backscattering.
- Absorption and scattering are per unit of world distance, typically per metre. Their `vector3` components refer to the renderer's three working channels. The EDF `color3` is converted to the working space and supplies emission per unit distance. A larger object with the same coefficients is optically thicker.

## What is integrated

For a distance `d` in a homogeneous medium with extinction `s = absorption + scattering`, each channel transmits `T = exp(-s d)`. A uniform emission coefficient `j` adds `j (1 − T) / s`, with limit `j d` at zero extinction. For example, the one-unit fog above transmits about 44.93% of a background beam before adding glow and scattered light.

The renderer integrates these terms analytically in front-to-back order along camera and continued surface rays. Connections to lamps, emissive triangles and the environment also account for extinction. A lamp with surface shadows disabled still undergoes extinction.

Each path segment samples one location in every scattering volume that it crosses. There the integrator samples each lamp, the surroundings and a glowing mesh, and one Henyey–Greenstein direction. The path goes on in that direction or behind the medium. From the camera it follows both, so that thin fog adds no grain to what lies behind. Each channel chooses the location as often as its light is scattered, which keeps the sum of the channels the same at every turn.

Scattering doesn't count towards the limit of bounces. White fog therefore stays white however thick it is. With zero bounces light is scattered once, which makes dense clouds too dark.

A density scales absorption, scattering and emission alike. The way through it then counts like another length in a homogeneous medium, and the laws above stay exact. One look for each cell on the way sums it, without chance. Empty blocks of eight cells a side are skipped. VDB files and media that move during a picture are unsupported. A custom global lighting haze is composited separately from bounded media.

The GPU integrates fog in the same way with a part of its shader that only scenes with fog receive.

## Output and baking

A transparent background retains medium emission and scattered RGB. Alpha approximates colored extinction with one minus the luminance of transmittance. An emissive vacuum can add RGB with zero alpha. For strongly tinted extinction, render against the final background to retain channel-specific transmission.

In frame lightmaps, `LightMix.volume` controls scattering when the first event is in a medium. Camera-segment scattering goes to the source's `volume.direct` contribution. The `volume.indirect` slot is reserved for paths with additional interactions after a first medium event, and is zero without bounces. Scattering after a surface bounce follows the first surface lobe. Visible self-emission remains part of the emission source, independent of the scattering control.

UV bakes include attenuation and visible emission at zero bounces. Enable at least one bounce to include scattered illumination in the indirect contribution. Volume boundaries cannot receive a surface bake. Automatic atlas selection skips them. Ambient occlusion and bent normals measure geometry only.

## Checks

The integration suite checks a mirrored slab from both sides and from inside, the forward beam solution for three anisotropies, source mixing, bake transmission and invalid bindings. White media must vanish in even light, and thick fog must match the brightness that Chandrasekhar and van de Hulst calculated. Two ignored tests compare the GPU with the CPU on a machine with an adapter.

```sh
cargo +1.99.1 test --locked --offline --profile ci -j 4 -p pentimento-renderer --test volume
cargo +1.99.1 test --locked --offline --profile ci -j 4 -p pentimento-renderer --test volume -- --ignored
```
