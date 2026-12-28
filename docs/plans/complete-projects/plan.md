# Complete editable projects

- **Plan status** Active
- **Current phase** Resource checks and save safety
- **Next slice** Exercise installed editors and recovery on each target.
- **Acceptance status** Partial
- **Issues** [Capacity and recovery findings](issues.md)

## Objective

Deliver the [first part of the project goal](../../goal.md#start-by-protecting-complete-projects).
The scene must survive a restart with every object, asset and edit intact.
UI and agent callers share the engine's project operations. The
[frontend decision](../../adr/ADR-001-active-frontends-and-contract-ownership.md)
describes the current clients.

## Acceptance

| ID | Observable result | Evidence kind | Environment | Mode | Status |
| --- | --- | --- | --- | --- | --- |
| P1 | Add object 257, edit, save, reopen in a fresh process, edit and save again. Preserve the whole scene, also for larger scenes, duplicates and imported parts. | System | egui and headless, native filesystem | Automated | Passed on Linux |
| P2 | Resource checks replace arbitrary aggregate ceilings. Damaged or oversized inputs preserve the document. Older projects still open. | Integration | Native filesystem | Automated | In progress |
| P3 | Protect newer edits during save, replacement and shutdown. Recover interrupted sessions and preserve the last good save. | User workflow | Native editor and headless | Automated and manual | Linux process-exit tests passed. Native Windows and Mac runs pending |
| P4 | Export only agreed destinations and preserve the previous set on failure. | Integration | Native filesystem and file dialogs | Automated | Linux filesystem tests passed |

## Decisions and milestones

1. **Accepted on Linux, P1.** Scene IDs, import, duplication, capture and
   validation share the hardware capacity policy. The reader accepts older
   projects without a separate object ceiling.
2. **Verifying, P2.** Check the index and arrays against real file lengths
   and the available memory. Include generated paint planes, sculpt displays,
   shared assets and editable polygons. Preserve exact bits and editable
   layers during [v4](../../project-format-v4.md) and
   [v5](../../project-format-v5.md) round trips. The reader checks packed
   layers one block at a time. The [Linux measurements](../../performance/projects.md#resting-paint-during-project-io)
   cover save, reopen and resave.
3. **Verifying, P3.** A save acknowledges only its captured revision. New,
   Open and close protect subsequent edits. Recovery snapshots and unfinished
   project writes use the same file publication code.
4. **Verifying, P4.** The exporter checks each destination and restores the
   earlier set after an interrupted OBJ publication. Keep the multi-file
   journal separate from single-file project replacement.

## Repeatable checks

Run these from the workspace root. The first command exercises the real scene
commands, including the [restart regression](../../../crates/scene/src/project_tests.rs).
It runs a child writer and compares the complete captured document on reopening,
then checks the next edit. The cases cover 257 primitives, 512 objects after
duplication, 300 identically named OBJ parts after deleting the source file and
1,024 primitives with 3,072 distinct texture bindings.

The [egui restart test](../../paint-sculpt-qualification.md#focused-egui-checks)
also passed on Linux using the native Add menu and Objects panel. It checked
the added sphere after two saves from separate editor processes, including
its rotation, scale, name, position, visibility and geometry. It compared the
rest of the inspected scene and every tile mesh with the original project.

```sh
PENTIMENTO_TEST_PROFILE=ci ./scripts/test-paint-sculpt-tools.sh --engine-only
cargo build --locked --profile ci -p pentimento-scene --all-features --bin pentimento-agent
python3 -B tests/agent/acceptance.py target/ci/pentimento-agent
python3 -B tests/agent/storage_pressure.py target/ci/pentimento-agent
```

The last command uses a Linux user and mount namespace. The
[public Rust example](../../project-format-v4.md#try-a-headless-round-trip)
exercises creation and revision from separate processes. The
[platform exchange](../../../.github/workflows/release.yml) opens a project
created on each other target and edits its imported texture and mask without
the original sources.

The [container tests](../../../crates/scene/src/project_file_tests.rs) cover
metadata beyond 64 MiB, impossible lengths, repeated references against a
small memory budget, during-write external changes and a forced process exit
before the writer finishes the header. A retry reclaims the recognized
partial file and preserves unrelated or complete files. The
[Linux pressure test](../../../tests/agent/memory_pressure.py) restricts a
live process's address space while opening a compact material recipe and
editing another document. It checks the original file, dirty state, undo,
redo and retry. [Project measurements](../../performance/projects.md)
include capture and reopening a five-million-face sculpt.

Windows and Apple silicon still need the native installer and cross-platform
exchange runs. Local Windows installer checks under Wine and the arm64 build
check provide earlier feedback.

## Ownership and constraints

The scene owns identities. The container owns file layout and publication.
The project reader prepares a detached scene before replacing the open one.
Validate through real commands and fresh processes on Linux first. A headless
test gives no evidence of a working native close dialog. No current P1 blocker.

**Composed-design review for P1** Not applicable. This removes a shared slot
count and the importer workaround from existing owners without introducing a
new boundary. Review the later revision and publication designs separately.

## Save safety design

The captured project is the authority for what a save includes. Compare a
content revision and document generation at save, replacement and recovery
boundaries. This covers edits made directly by Rust callers without a UI
command. Avoid hashing on every frame. Refuse replacement when the current
revision cannot be established or no longer matches the decision.

The project owner keeps the last successful revision and owns the background
worker until completion. Desktop integration owns confirmation and the local
recovery directory. An autosave must never change the chosen project path or
clear the unsaved state. An interrupted recovery write leaves the previous
recovery available. The same native policy serves egui, CEF and Dioxus.
Headless hosts must be able to inspect and protect revisions without a window.
Test stale save and open completions, cancellation, worker shutdown, pending
commands, conflicting writes, recovery and explicit discard.


## Additional Linux evidence

The [storage pressure client](../../../tests/agent/storage_pressure.py) fills
a private 4 MiB tmpfs. It checks real short writes on project save and OBJ
publication, byte equality of the last good save, cleanup, reopening from a
second process, retention of in-memory edits and a successful retry.

The [export tests](../../../crates/scene/src/export/publication.rs) include
a second process that exits in the middle of publishing an OBJ set. Retrying
with the same paths restores the prior model, materials and images and removes
newly created outputs before reporting conflicts. If another program changed
one of those files, Pentimento preserves it and reports where to find the
backup. A concurrent writer cannot claim the same export.

The [desktop handoff](../../../tests/agent/desktop_roundtrip.py) opened an agent-authored animated project in a fresh
X11 session. Zooming and saving changed the stored camera distance from 8.66
to 6.928. The agent reopened the edited file, compared the rig and mesh with
the inputs and continued posing it. This also exposed a false dirty status
caused by assigning persistent IDs in entity table order. The regression test
changes that order without changing the artwork.
