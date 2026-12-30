# Pictures

[Back to the README](../../README.md)

| File | What it is |
| --- | --- |
| `ceramic.png` | [Native studio render](../renderer.md) on an NVIDIA GeForce RTX 5090 Laptop GPU, 768 × 448, 64 samples per pixel, five bounces, ceramic MaterialX overlay and built-in denoising. |
| `octopus.jpg` | The picture in the Materials part of the README: the reef rendered by Pentimento at 2560 × 1600 as a linear .exr file on 2026-12-25, graded in Crispen and reduced to 1920 × 1200. |
| `painting.jpg` | The picture at the top of the README: an unretouched screenshot of the native CEF editor in the Paint workspace, 1920 × 1080, taken on 2026-12-25 with the same scene: 30 objects and 6.4 million triangles. |
| `surface-finishes.png` | The WebGL [surface study](../../tests/agent/finishes.py) on 27 December 2026. This is the 900 × 200 masked PNG downloaded from the editor in Chromium. |
| `social.jpg` | The link preview of the repository, 1280 × 640, made from `octopus.jpg`. It is set by hand under Settings, General, Social preview. |

## Continuous integration capture

`native-projection-20261014.jpg` is an unchanged copy of `paint-after-projection.jpg` from the public native CEF qualification artifact. It shows the actual native editor, projection-paint controls and the qualification test scene. It is a dated CI capture, not a generated mockup, a new interactive test or a hardware-performance benchmark.

- Workflow run: [native-cef-qualification, 2026-10-14](https://github.com/MrScripty/Pentimento/actions/runs/38505173300)
- Artifact: [native-cef-69084ae1ae1b79c7e13e7ed278a161f83f015ed5](https://github.com/MrScripty/Pentimento/actions/runs/38505173300/artifacts/11867009988)
- Application source recorded in the artifact's `result.json`: [`69084ae1ae1b79c7e13e7ed278a161f83f015ed5`](https://github.com/MrScripty/Pentimento/commit/69084ae1ae1b79c7e13e7ed278a161f83f015ed5). The workflow head was `fa1d78fe58e2e9a2f77a277fdb76ab99ad4291b7`; these are distinct identities.
- Capture: 1920 × 1080. The receipt records native inputs, nonempty projection source, live projection and applied projection for this image.
- Original ZIP SHA-256: `89ad3a905ffbcc2a3e336bfa519e586409d9112e9fc4d1d72eb857e44e357863`
- Preserved JPEG SHA-256: `e26d92bd49823c4409e7af1b069714fd7cbe016906d47eab340741d22fe5ad69`

The artifact's automated receipts describe their bounded checks. They do not establish general feature completeness, artwork quality or physical GPU performance. README setup continues to follow the current source; this image does not certify later code.
