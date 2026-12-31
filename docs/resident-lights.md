# Lighting on the resident GPU paths

Use the built-in `Lights` with [resident Lambertian or GGX rendering](renderer.md#choosing-a-device). Both paths accept a constant environment and up to 32 analytic sources in any combination of the five types below. Lamp colors enter as scene-linear Rec.709 and are converted to the job's working primaries. Each source accepts `shadows`, which defaults to true.

| Kind | Geometry | Intensity |
| --- | --- | --- |
| `directional` | `direction` points **toward** the light. | Irradiance on a perpendicular surface |
| `point` | `position` is the source location. | Total isotropic power, divided by 4π and squared distance |
| `spot` | `direction` points **out** from `position`. Supply cone half-angles in radians. | On-axis radiant intensity per steradian, divided by squared distance |
| `rectangle` | `center`, `axis_u` and `axis_v` describe a planar parallelogram. | Surface radiance |
| `disk` | `center`, `axis_u` and `axis_v` describe a planar ellipse. | Surface radiance |

## Try a soft key light

The following [worker](render-agent.md) requests place a white disk two units above a diffuse receiver. The camera sits between them. A circular source of radius one at this distance gives a projected solid angle of π/5 at the center. The expected central RGB is approximately `[0.1,0.05,0.15]`.

```jsonl
{"version":1,"request_id":"scene","command":{"op":"load","working_space":"rec709","scene":{"meshes":[{"id":7,"positions":[[-5,-5,0],[5,-5,0],[0,5,0]],"indices":[0,1,2]}],"materials":[{"base_color":[0.5,0.25,0.75,1],"dielectric_f0":[0,0,0]}]},"lights":{"environment":[0,0,0],"sources":[{"kind":"disk","center":[0,0,2],"axis_u":[2,0,0],"axis_v":[0,-2,0],"color":[1,1,1],"intensity":1}]}}}
{"version":1,"request_id":"check","command":{"op":"render_diffuse_gpu","size":[17,13],"samples":128,"format":"stats","job":{"device":"gpu","settings":{"eye":[0,0,1],"vertical_fov":1,"bounces":0}}}}
```

For a spot in the same location, replace the source with the following record.

```json
{"kind":"spot","position":[0,0,2],"direction":[0,0,-1],"inner_angle":0.25,"outer_angle":0.5,"color":[1,1,1],"intensity":4}
```

The cone has full intensity up to the inner angle, then a cubic fade in cosine space to zero at the outer angle. Equal angles give a hard edge. Choose angles with 0 ≤ inner ≤ outer ≤ π/2 and outer greater than zero.

## Sampling and visibility

Area lights emit from one side. The cross product `axis_u × axis_v` points out of the emitting face. Use full widths or diameters, including for a disk. The vectors can be skewed and must span a nonzero area. Reverse one axis to flip the face. Enlarging a source at fixed radiance increases its emitted power.

Each Lambertian hit samples a uniform point on each area lamp. GGX also samples a direction from the visible microfacet normals, checks whether that direction reaches the emitter, and combines both strategies using their solid-angle densities. This helps narrow highlights. The resident and general integrators draw different random samples, so compare converged means across devices.

Shadow rays to finite sources stop at the sampled light position. Glass uses [straight-line attenuation](renderer.md#resident-ggx-surfaces). Analytic sources illuminate surfaces and do not appear as visible geometry or occlude each other. MaterialX light shaders, emissive meshes and custom lighting callbacks require the general renderer. Unsupported resident requests return errors.
