# Nested dielectric solids

The CPU, hybrid GPU and resident GGX renderers follow changing indices of refraction (IOR) through layered glass. Use one mesh per closed boundary, with consistent outward normals and enough separation between surfaces for the ray offset. Each material's `ior` is its **absolute** refractive index. Air is 1. A liquid surrounded by glass might use 1.33 inside a shell with IOR 1.5.

For example, prepare the two materials below for outer and inner meshes. Their indices are 0 and 1 in the scene's material vector.

```rust
use pentimento_renderer::Material;

let glass = Material {
    base_color: [1.; 4],
    transmission: 1.,
    ior: 1.5,
    dielectric_f0: [0.04; 3],
    roughness: 0.03,
    ..Default::default()
};
let liquid = Material {
    ior: 1.33,
    dielectric_f0: [((1.5_f32 - 1.33) / (1.5 + 1.33)).powi(2); 3],
    ..glass.clone()
};
let materials = vec![glass, liquid];
```

## Boundary rules

- A transmitted ray pushes the object and its IOR on entry. On exit the enclosing IOR becomes active again. Reflections, cutout tests and diffuse transmission through thin sheets leave the stack unchanged.
- The renderer uses the incident-to-transmitted index ratio for Snell refraction, total internal reflection, angle-dependent Fresnel and the squared radiance factor. The example's first two ratios are `1 / 1.5` and `1.5 / 1.33`. After both crossings the radiance factor is `1 / 1.33²`. The geometric side of the face determines entry and exit, including near smooth silhouettes.
- `dielectric_f0` remains the authored normal-incidence reflectance. For a physical neutral interface, use `((n1 - n2) / (n1 + n2))²` in each channel. Matching indices with zero F0 gives straight transmission. Tint applies once per entry and is independent of distance. Use a [bounded medium](volume.md) for absorption that varies with path length.
- Start outside all shells. A ray starting inside a single solid may encounter one unmatched exit to air. The renderer does not reconstruct the starting medium if a camera inside one shell first encounters a different shell.
- Keep shells nested or disjoint. On a sampled path, repeated entry to an active object or exit through the wrong object fails native frame rendering and explicit radiance probes. This check is path-based. It does not validate the entire topology or detect every open mesh. Preview and UV bake paths assume valid geometry.
- Budget one bounce per transmitted interface. A ray crossing both example solids completely needs at least four bounces. The resident GGX mode has a 16-bounce limit and rejects MaterialX bindings. CPU and hybrid rendering also support transmissive MaterialX surfaces.

The material model samples isotropic GGX facets with a small minimum width. Analytic lamp shadow rays travel straight through glass and accumulate transmission and entry tint. They cannot focus light into refractive caustics.

## Verification

```sh
cargo +1.99.1 test --locked --offline --profile ci -j2 -p pentimento-renderer --test glass
cargo +1.99.1 test --locked --offline --profile ci -j2 -p pentimento-renderer --test glass -- --ignored
```

The first command tests the interface radiance factor, refraction toward a small target at an analytically predicted position, the camera-inside case and invalid crossing order. The second needs a hardware compute adapter and compares the three render paths.
