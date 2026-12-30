# Continuous integration

The workflows run on relevant pull requests, a weekly schedule or an explicit
dispatch. A normal push starts no parallel set of branch checks. Superseded
pull request jobs can be cancelled. Release jobs finish independently.

| Change | Checks |
| --- | --- |
| Rust engine, editor consumers or agent contract | [Engine and editors](../.github/workflows/paint-sculpt-tools.yml) builds one feature set for the engine, geometry, painting, IPC and egui tests. It also exercises the JSON protocol from new processes, packages the SDK, runs the embedded host and checks the editor consumers. |
| Svelte, Electron UI or IPC | [UI](../.github/workflows/ui.yml) runs contract, behavior, type and accessibility checks. |
| Native browser boundary or Electron runtime | [CEF](../.github/workflows/native-cef-qualification.yml) and [Electron](../.github/workflows/electron-runtime.yml) have separate runtime checks. |
| Dependency manifests, lock files or maintained patches | [Dependency repairs](../.github/workflows/dependency-repair-qualification.yml) and [Dioxus versions](../.github/workflows/dioxus-cohort-probe.yml) cover the affected package groups. |
| Brush spacing proof | [Lean](../.github/workflows/lean-brush-spacing.yml) runs for changes to the proof. |
| Every pull request, weekly or manual | [Full frontend checks](../.github/workflows/verify.yml) build every frontend and run the launcher and rendered controls. |
| Release candidate | [Release](releases.md) checks the actual downloads and exchanges projects among the installed agents. A separate tagged dispatch can publish a prerelease. |

## Repeat the engine job

Use the toolchain and system dependencies in the workflow. No browser or
display server is needed. The CI profile leaves most graphics dependencies
unoptimized and optimizes the geometry, lighting and paint loops. Local
development, performance measurements and distribution keep their own profiles.

```sh
PENTIMENTO_TEST_PROFILE=ci ./scripts/test-paint-sculpt-tools.sh --engine-only
cargo build --locked --profile ci -p pentimento-scene --all-features --bin pentimento-agent
python3 -B tests/agent/acceptance.py target/ci/pentimento-agent
```

The script checks that the required tests actually passed. The standalone
`./scripts/test-sculpt-geometry.sh` checks the smaller sculpt-only configuration
when that feature boundary matters.

## Measure runner use

Run `python3 scripts/ci-usage.py --revision <commit>` with Python 3.11 or
newer and an authenticated GitHub CLI. Use the pull request merge commit
when GitHub ran the checks there. The script reads job timestamps and sums
time across parallel runners, including completed retries and cancelled work.
Use `--files` with saved job response files for offline comparison.

To estimate cost at your own rate, pass `--rate ubuntu-24.04=0.01`, replacing
the example label and rate with yours. Repeat for each runner. The estimate
uses fractional minutes and excludes queueing, artifact storage and billing
adjustments. Record wall time separately when optimizing feedback latency.

The [previous push](https://github.com/MrScripty/Pentimento/commit/c88fc989b1f7c3cd61c20be36abf6f570588964e)
on 26 December 2026 used **245.75 Linux runner-minutes**. All five jobs
succeeded. The jobs ran concurrently.

| Job | Runner | Minutes |
| --- | --- | ---: |
| [Full frontends](https://github.com/MrScripty/Pentimento/actions/runs/51921800731/job/160530560277) | Ubuntu 24.04 | 114.55 |
| [Engine integration](https://github.com/MrScripty/Pentimento/actions/runs/51921800827/job/160530560332) | Ubuntu 24.04 | 73.22 |
| [Geometry](https://github.com/MrScripty/Pentimento/actions/runs/51921800741/job/160530560046) | Ubuntu 24.04 | 40.18 |
| [Electron](https://github.com/MrScripty/Pentimento/actions/runs/51921800838/job/160530659477) | Ubuntu 22.04 | 11.95 |
| [Sculpting](https://github.com/MrScripty/Pentimento/actions/runs/51921800731/job/160530559978) | Ubuntu 24.04 | 5.85 |

Compare the next two hosted runs with the same affected packages. Keep
cold and warm caches separate. A local run cannot establish a hosted saving.

## Coverage gaps found during integration

| Symptom | Check that missed it | Regression to keep |
| --- | --- | --- |
| A browser close-warning poll blocked an explicit save | Isolated storage actions | [Simultaneous requests](../tests/browser/storage.mjs) in the same JavaScript turn |
| Glass erased reflections over black in WebGL | Counting changed pixels between plain and glass materials | [Studio reflection, alpha and magnification](../tests/agent/finishes.py) in the real renderer |
| Changing height metadata also changed the precision of the artist's export notice | Checking only the PNG bytes | [Paint, resize and export](../crates/scene/src/paint_tool_tests.rs) with the actual command response |

When a defect first appears in the weekly job or a release candidate,
record the affected workflow here and move the smallest reproducer into
the corresponding pull request check if it can run there.
