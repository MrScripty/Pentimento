# Native CEF qualification

`cef-paint-sculpt.mjs` launches the built canonical CEF application, attaches to
its real renderer for DOM inspection, and sends every user action through X11
with xdotool. It never injects a mocked IPC transport or direct engine command.
Native window RGB readback is compared before/after strokes and written as JPEG
quality 85. JSON result markers, engine stroke-start logs, screenshots, source
commit and environment information are retained outside the repository.

The hosted job builds the host and helper together and runs the existing
binary under Xvfb with Mesa software Vulkan. Set
`PENTIMENTO_CEF_PREBUILT=1` after a local `./launcher.sh --build --frontend cef`
to test that exact executable. Otherwise the test builds before launching.

## Runtime verification

The launcher checks the adjacent archive identity against the single CEF
binding in Cargo.lock and verifies 231 SHA-256 hashes in the
[runtime manifest](../../scripts/cef-runtime-linux64.json). These include
the shared libraries, sandbox helper, runtime data, credits and translations.
On a binding update, compare the archive name and published SHA-1 to the
[CEF builds index](https://cef-builds.spotifycdn.com/index.html) and obtain the
archive through the reviewed distributor. Generate the candidate manifest
with Python 3.11 or newer and review it alongside the lock change.

```sh
python3 scripts/cef-manifest.py "$CEF_ARCHIVE" > scripts/cef-runtime-linux64.json
node scripts/cef-runtime.mjs target/debug Cargo.lock
node --test tests/ui/cef-*.test.mjs
```

The test asks Chromium for renderer process IDs. It checks each belongs to
the current app, has a nested PID namespace, zero effective capabilities,
no new privileges and an additional seccomp filter compared with the host.
It rejects sandbox bypass flags. See
[Chromium’s Linux sandbox](https://chromium.googlesource.com/chromium/src/+/HEAD/sandbox/linux/README.md).
These checks cover renderers on this Linux host. They do not measure hardware
graphics performance or verify a different operating system.

CEF's existing `--remote-debugging-port=0` option is enabled only on the test
process. The port is ephemeral and loopback bindings are verified with `ss`
before attachment. The process group, including the endpoint, is killed in the
script's finally block and bounded by the job timeout. No listener is enabled
by default and no security flags are weakened by the harness.

References checked for this path:
- [Official CEF binary distribution documentation](https://chromiumembedded.github.io/cef/general_usage#using-a-binary-distribution) links the Spotify CEF build CDN used by download-cef.
- [Chromium remote debugging socket implementation](https://github.com/chromium/chromium/blob/main/chrome/browser/devtools/remote_debugging_server.cc) binds 127.0.0.1 or ::1.
- The local CEF 154.0.34 run verified an ephemeral listener bound to loopback.

The test covers startup/bootstrap, actual Grab selection and radius update,
widget-drag capture, a visible sculpt stroke, Tab ownership, Exit/reentry,
canvas creation, paint settings/stroke/undo, and production live/apply events.
The history extension retains all original assertions and adds undo, redo,
active-stroke Escape rollback and redo-branch invalidation. Its pixel oracle uses
three unchanged captures at both endpoints, compares the pixels that actually
deformed, and requires both visible motion and restoration within measured frame
noise. Escape is tested only after visible active-stroke deformation is established.
The helper's synthetic negative tests cannot substitute for this native run.
Input regressions also commit an out-of-range radius while the current value is
already at its upper bound, checking the number, slider and actual preset receipt.
After a modal closes under a stationary pointer, a native press and one-pixel
move must paint locally at that pointer, with no line from the old scene hover;
Undo must restore the preceding canvas. UI-owned hover is never replayed.
It uses the default scene's sphere and default camera as a reproducible fixture.
A failed stage produces a failure result and screenshot; it must not be reported
as an interaction pass just because the window appeared.

This gate does not prove layered-stroke self-intersection freedom, all sculpt
tools, every imported mesh, scaled-object gizmo accuracy or historical replay.
Those require their own qualified tests. The [manual checklist](../../docs/paint-sculpt-qualification.md#native-cef-gate)
covers additional cases. The local software-rendered Linux run on 28 December
2026 passed all 29 checks with 418 native inputs. It verified that typing a
decimal radius kept the sphere under the brush and that a manual projection
left painted receivers even when live projection already showed the result. Repeat the full workflow on the release revision
and inspect the retained evidence before claiming hosted coverage.

## Software-rendered diagnostic qualification

The hosted runner sets `PENTIMENTO_CEF_RENDERING=software` for the qualification
process only. This passes `--disable-gpu --disable-gpu-compositing` to CEF, matching
[CEF's official software-OSR sample](https://github.com/chromiumembedded/cef/blob/master/tests/shared/browser/client_app_browser.cc).
Bevy continues to use Mesa Vulkan. Sandbox, security, certificate and network
settings are unchanged. This qualifies software-rendered native controls and 3D
interaction; it does not qualify hardware-accelerated CEF.

The harness fails within 30 seconds if the actual CEF framebuffer/first captured
paint is missing. It checks native toolbar and sculpt-panel pixels, as well as
DOM controls. Geometry capture waits for a post-finalization receipt matching the
specific new stroke ID; a Start or pre-finalization End marker is insufficient.
Cancellation also requires that exact transaction's cancellation receipt. The
original geometry pixel assertion and gesture timing are retained. Per-input
work timings are logged only in the qualification process, and any rejection is
reported explicitly. Image inspection remains required even when these gates pass.
