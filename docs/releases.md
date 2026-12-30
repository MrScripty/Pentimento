# Building release candidates

Use the repository lockfiles. The local Linux checks used Rust 1.99.1.
Run these commands at the repository root. Set the release profile variables
from the [workflow](../.github/workflows/release.yml) to reproduce its build
settings on a smaller machine.

## Native packages

Install the platform build tools and the prerequisites in the release workflow.
The default candidate contains the egui editor, the command-line agent, license
notices and project and API documentation. Use Python 3.11 or newer.

```sh
cargo test --locked --profile ci -p pentimento -p pentimento-scene --features pentimento/egui,pentimento-scene/agent --lib --bins
cargo build --locked --release -p pentimento -p pentimento-scene --features pentimento/egui,pentimento-scene/agent --bins
python3 scripts/package-release.py
```

Use a clean output directory or specify a new one with `--out`. Set `--build`
to the directory containing both executables when using a custom target dir.

| Platform | Installer | Verification performed by the script |
| --- | --- | --- |
| Linux x86-64 | Debian package | Install into a private dpkg root, reinstall after a crash, check recovery and purge |
| Apple silicon | pkgbuild package | Check arm64 binaries and the ad hoc signature, install and reinstall on the release runner, verify the installed app |
| Windows x86-64 | Inno Setup 6 | Install per user, reinstall after a crash, check recovery and uninstall |

Run Windows packaging on a disposable machine. It changes per-user installation
state. A local macOS run expands the package into a temporary directory.
The release runner uses the system installer. Each job compares the staged
executables and notices to the installed bytes, starts the installed
editor with `--version` without a display and runs the
[agent acceptance suite](../tests/agent/acceptance.py) from the installed
resources. The [API guide](agent-api.md) and runnable clients live under
`/usr/lib/pentimento` on Linux, `Pentimento.app/Contents/Resources` on
macOS and the installation folder on Windows. The release workflow also
exercises the [egui object, brush and animation workflows](paint-sculpt-qualification.md#focused-egui-checks)
using the executables extracted from the Linux package. Reinstallation
exercises replacement at the current version. Test an older installed
version separately before promoting a release.

An ad hoc signature establishes no developer identity. Windows signing,
macOS notarization and native Windows and Mac verification are outstanding.
The Linux and Windows installers have been exercised locally using a private
dpkg database and an isolated Wine prefix respectively. Other frontends
remain source builds.

### Open an installed project

Run `pentimento --open "/path/to/Sketch.pentimento"` or pass one project as
the only argument. An explicit file opens in a new editor process and leaves
older recovery snapshots available for a normal launch. Run
`pentimento --help` for the command line. The native egui, Dioxus and CEF
builds use the same entry point.

On Linux install `desktop-file-utils` and `shared-mime-info` for packaging.
The package associates the [desktop entry](https://specifications.freedesktop.org/desktop-entry/latest-single/)
with the [shared MIME type](https://specifications.freedesktop.org/shared-mime-info/latest-single/)
`application/x-pentimento`. Packaging builds both databases in a private
install root and checks the resulting handler. The Linux release job opens
a project both ways. It checks the depth view, delivers complete keyboard
shortcuts between frames, cancels a close with unsaved edits, saves and
renders the project, then confirms that the agent can continue editing.
See the [desktop workflow](paint-sculpt-qualification.md#desktop-project-round-trip)
for the local command and dependencies.

On Windows the installer adds a per-user [Open With entry](https://learn.microsoft.com/en-us/windows/win32/shell/how-to-include-an-application-on-the-open-with-dialog-box)
for `.pentimento` using [Inno Setup registry entries](https://jrsoftware.org/inno-setup/documentation/topic_registrysection.htm).
It leaves the existing default alone and checks the registered command after
reinstallation.

On macOS the bundle declares a [project type](https://developer.apple.com/documentation/bundleresources/information-property-list/utexportedtypedeclarations)
and registers as an alternate editor. The [Finder handler](../crates/app/src/finder.rs)
uses [Open Documents](https://developer.apple.com/documentation/coreservices/kaeopendocuments)
to queue one project at a time. The same discard and pending-save checks
apply to a running editor and a fresh launch. The handler and its descriptor
test cross-compile for Apple silicon. Verify both launch cases on a Mac
before shipping. File → Open and the command-line option are also available.

### Check the dependency notices

Native and web packages include `DEPENDENCY_NOTICES.json` as well as the
project license and notices. The [collector](../scripts/release_notices.py)
uses [Cargo's build graph](https://doc.rust-lang.org/cargo/commands/cargo-tree.html)
and [package metadata](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html)
for the specific target and release features. It includes build dependencies.
Vite lists the npm packages contributing to browser chunks, plus Tailwind's
generated styles. Each package references its license files by the SHA-256
of the included UTF-8 text. Identical files share one entry.

Review the [additional notices](../scripts/notices/README.md) on dependency
updates. The check verifies version, platform, lock entries, notice references
and text digests. It does not decide whether a distribution meets every
licensing requirement. The source archive contains vendor provenance.

For a cross-built Windows binary, prepare the inventory on the compilation
host and give its path to `package-release.py --notices` on the test system.

```sh
python3 -B scripts/release_notices.py --target x86_64-pc-windows-gnu --output windows-notices.json
python3 -B scripts/release_notices.py --verify windows-notices.json --platform win32
```

## Web distribution

Install Node, npm and Python 3.11 or newer, then build the standalone Svelte and WASM application.

```sh
npm ci --include=optional
rustup target add wasm32-unknown-unknown
version="$(cargo pkgid --locked -p wasm-bindgen)"
cargo install --locked wasm-bindgen-cli --version "=${version##*@}"
npm run build:web
python3 -m http.server 8080 --bind 127.0.0.1 --directory dist/web
```

Open [the local editor](http://127.0.0.1:8080/). Deploy the contents of
`dist/web` on an HTTPS origin with the WASM MIME type `application/wasm`.
WebGL 2 is required. **Open** takes one project. For **Import**, select a
model together with its external materials, buffers and textures. A GLB can
carry them in one file. Save downloads a standalone project. The browser
leaves the original file in place. Export a model as GLB or save paint maps
together in a ZIP archive.

**Present → Save picture** downloads a PNG or linear EXR at the requested
dimensions. Choose **Viewport** to render through WebGL or **Path tracer**
for CPU rendering. A viewport EXR needs floating-point render attachments.
If the graphics device cannot hold the requested buffers, choose a smaller
size or use the path tracer. Clear backgrounds omit the ground.

Every two minutes an active tab attempts to store a checkpoint in IndexedDB.
Use **File → Recover browser copy** on the same origin. Cancel skips a copy.
Recovery uses the browser's storage quota. Clearing site data removes these
copies. Keep downloaded backups, particularly before closing a tab.

To compare both builds with a local Chromium executable on Linux, install Pillow and run

```sh
CHROMIUM_PATH="$(command -v chromium)" HEADED=1 xvfb-run -a python3 tests/agent/browser_roundtrip.py target/release/pentimento-agent
```

## Distribution and publication

Dispatch **Release candidate** manually with publication off. Review all three
platform jobs, the cross-platform project exchanges, the packaged egui and
browser round trips and the seven archives and installers in
`verified-release`. Check them with `sha256sum --check SHA256SUMS` in the
download directory. The source archive includes the compatible workspace
crates. The [SDK archive](rust-sdk.md) includes the libraries and both
independent hosts. The API archive contains generated Rust documentation.

Publication requires a separate deliberate dispatch from the matching
`v<workspace version>` tag with publication enabled. Configure the GitHub
`release` environment and its reviewers before using it. The job checks
the version and digests, attests the downloads and drafts a prerelease with
the three installers, their source archive and `SHA256SUMS`. Only people who
can write to the repository see a draft. Attach other files such as demo
scenes with `gh release upload`, together with their own digests, review the
notes and downloads, then publish the draft. The web, SDK and API archives
stay with the workflow run.

See [CI coverage and runner costs](ci.md) for routine checks. Scheduled verification covers the frontend
matrix. Pull request checks use path filters and cancel superseded runs.
