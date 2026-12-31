# pentimento-renderer

Use this Rust crate to trace in-memory triangle scenes, evaluate [MaterialX surfaces](../../docs/renderer.md#materialx) and return linear pixels or encoded PNG and EXR bytes. It has no dependency on the editor, Bevy, the project format, a window system or a running display. It shares ray acceleration and memory checks with the adjacent `painting` crate.

## Embed in Rust

In a separate Cargo project, point the dependency at a Pentimento checkout. This selects a CPU-only build without wgpu.

```toml
[dependencies]
pentimento-renderer = { path = "../Pentimento/crates/renderer", default-features = false }
```

The [complete example](examples/headless.rs) renders two views of one triangle into ACEScg EXRs without file I/O. To exercise it directly from the Pentimento root, run the following command. The examples were tested with Rust 1.99.1. Use `cargo +1.99.1` if your default toolchain is older.

```sh
cargo run --locked -p pentimento-renderer --no-default-features --example headless
```

1. Build a `Scene` from indexed `Mesh`es, `Material`s and optional `Texture`s. Use metres, Y up, unique mesh IDs and linear Rec.709 RGB. Mark sRGB byte textures explicitly. Supply signed linear ACEScg color in `Texture::acescg` as straight RGBA float pixels instead of bytes.
2. Prepare the geometry once with `Renderer::new(scene, lights)`. Use `Renderer::with_space(scene, lights, ColorSpace::AcesCg)` for ACEScg transport. Implement `Lighting` to provide custom light sampling or pass the built-in `Lights`.
3. Optionally compile surfaces using `MaterialX::parse` or `MaterialX::with_images`. To honor [embedded profiles](../../docs/color-management.md), use `MaterialImage::from_file` with the encoded bytes and corresponding decoded samples, then `MaterialX::with_managed_images`. Pass a map from mesh IDs to compiled surfaces to `set_materials`. This replaces all overrides atomically. An empty map restores authored surfaces.
4. Submit a `Job` with camera, sample budget, device, output space and optional passes. `render` calls the progress callback between batches with completed and total rows. Returning false cancels the job and yields `Ok(None)`. The next job starts with an empty film.
5. Read `frame.pixels()` for premultiplied scene-linear RGBA in row-major order, or use `frame.encode(OutputFormat::Exr)`. PNG requires Rec.709 output and no extra passes. See the [color controls](../../docs/renderer.md#color-management).

Enable default features to include the hybrid GPU path. Set `job.device = RenderDevice::Gpu` to use hardware traversal and CPU shading. A GPU request returns an error if the adapter is unavailable. Repeated jobs on one renderer reuse the device.

## Relight or bake

Call `renderer.lightmap(&job, progress)` to record [one camera frame](../../docs/renderer.md#frame-light-maps) on either device. Iterate over `frame.sources()` to discover the available light names. Each mix starts from the same raw capture.

```rust
use pentimento_renderer::{FrameLightmap, LightMix};

fn dim_sky(frame: &FrameLightmap) -> Result<Vec<u8>, String> {
    let mut mix = LightMix::default();
    mix.sources.insert("environment".into(), [0.5; 3]);
    frame.exr(&mix)
}
```

Use `frame.pixels(&mix)` for an in-memory preview. For a game texture, use [`renderer.bake(&settings, progress)`](../../docs/baking.md) with the receiving mesh ID and its texture coordinates.

## Other clients

The [render agent](../../docs/render-agent.md) accepts JSON Lines on standard input and returns images or compact statistics on standard output. To start from a saved Pentimento project, use [the project adapter](../../docs/renderer.md) or `pentimento_scene::RenderOptions::prepare_file` with the scene crate's `agent` feature. This keeps project reconstruction outside the tracing library.

Use `FrameLightmap::archive_exr(&mix)` to save an editable single-file EXR. Reopen its bytes with `FrameLightmap::from_archive` to mix lights, receivers and scattering components without retracing. For a smaller compositing file use `FrameLightmap::exr`. The [worker examples](../../docs/render-agent.md) show the restart workflow and optional Python OpenColorIO integration.
