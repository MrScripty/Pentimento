# Lamps of inline scenes

The built-in `Lights` of the [Rust crate](../crates/renderer/README.md) and the [worker](render-agent.md) take a constant environment and up to 128 sources in any combination of the types below. Lamp colors enter as scene-linear Rec.709 and are converted to the job's working primaries. Each source accepts `shadows`, which defaults to true.

| Kind | Geometry | Intensity |
| --- | --- | --- |
| `directional` | `direction` points **toward** the light. | Irradiance on a perpendicular surface |
| `point` | `position` is the source location. | Total isotropic power, divided by 4π and squared distance |
| `spot` | `direction` points **out** from `position`. Supply cone half-angles in radians. | On-axis radiant intensity per steradian, divided by squared distance |
| `rectangle` | `center`, `axis_u` and `axis_v` describe a planar parallelogram. | Surface radiance |
| `disk` | `center`, `axis_u` and `axis_v` describe a planar ellipse. | Surface radiance |

## Try a soft key light

These worker requests place a white disk two units above a diffuse receiver. The camera sits between them. A circular source of radius one at this distance gives a projected solid angle of π/5 at the center. The expected central RGB is approximately `[0.1,0.05,0.15]`, plus a small reflection.

```jsonl
{"version":1,"request_id":"scene","command":{"op":"load","working_space":"rec709","scene":{"meshes":[{"id":7,"positions":[[-5,-5,0],[5,-5,0],[0,5,0]],"indices":[0,1,2]}],"materials":[{"base_color":[0.5,0.25,0.75,1],"dielectric_f0":[0,0,0]}]},"lights":{"environment":[0,0,0],"sources":[{"kind":"disk","center":[0,0,2],"axis_u":[2,0,0],"axis_v":[0,-2,0],"color":[1,1,1],"intensity":1}]}}}
{"version":1,"request_id":"check","command":{"op":"render","size":[17,13],"samples":128,"format":"stats","job":{"device":"gpu","settings":{"eye":[0,0,1],"vertical_fov":1,"bounces":0}}}}
```

For a spot in the same location, replace the source with the following record.

```json
{"kind":"spot","position":[0,0,2],"direction":[0,0,-1],"inner_angle":0.25,"outer_angle":0.5,"color":[1,1,1],"intensity":4}
```

The cone has full intensity up to the inner angle, then a cubic fade in cosine space to zero at the outer angle. Equal angles give a hard edge. Choose angles with 0 ≤ inner ≤ outer ≤ π/2 and outer greater than zero.

## Sampling and visibility

Area lights emit from one side. The cross product `axis_u × axis_v` points out of the emitting face. Use full widths or diameters, including for a disk. The vectors can be skewed and must span a nonzero area. Reverse one axis to flip the face. Enlarging a source at fixed radiance increases its emitted power.

Each hit samples a uniform point on each area lamp. Glossy surfaces also sample a direction from the visible microfacet normals, check whether that direction reaches the emitter, and combine both using their solid-angle densities. This helps narrow highlights. The two devices draw different random samples, so compare converged means.

Shadow rays to finite sources stop at the sampled light position. Shadows through [glass](glass.md) follow a straight line. Lamps illuminate surfaces and do not appear as visible geometry or occlude each other. MaterialX light shaders and glowing meshes work next to them.
