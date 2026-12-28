# Headless agent workflows

- **Status** Active
- **Acceptance** A Rust consumer, the JSON agent and real editor hosts share an editable artwork
- **Goal** [Agents as primary users](../goal.md#make-agents-primary-users)

Use the editable document as the transaction boundary. Give a Rust caller an
owned session with typed edits and queries. Use the same implementation from
a JSON lines binary. Only the CLI owns standard input and output. Validate
edits on detached data and publish a whole batch at once. Record history and
the last saved content separately. A stale request or cancelled batch must
not change the current document, history or output files.

1. Exercise discovery, inspection, conditional edits, failure, grouped undo
   and redo through the Rust library and binary. Include an invalid operation
   after a valid one. Compare revisions and document content.
2. Use the existing geometry, brush, project and export implementations to
   build, sculpt, paint, light, save, reopen and export a model. Reopen through
   the editor and compare the persisted state. Test explicit paths and file
   conflicts on a native filesystem.
3. Render a reproducible CPU preview from the same mesh and texture data.
   Verify image content, cancellation and deterministic sampling. Record which
   properties the offline renderer supports and what still differs from the
   interactive viewport.

Keep private scene types out of the public API. Revisit snapshot history when
measured copy costs prevent real projects from fitting. Revisit the public
version before changing an existing operation, output or unit.

## Repeatable checks

- The [Rust consumer](../../examples/rust-agent) depends on the engine. The
  [JSON workflow](../../tests/agent/workflow.py) uses two processes, exercises
  rollback and stale revisions and checks the picture and model after reopening.
- [Acceptance](../../tests/agent/acceptance.py) runs against one executable,
  including the one extracted from a release candidate. The
  [stream client](../../tests/agent/stream.py) cancels a render in progress
  and checks the destination. Rust callers can return false at a progress
  boundary. See [progress and cancellation](../agent-api.md#progress-and-cancellation).
- The [editor handoff](../../tests/agent/desktop_roundtrip.py) opens one
  project in each requested Linux host. It compares frames, camera movement,
  editable state and the picture each host saves. The
  [browser check](../../tests/agent/browser_roundtrip.py) sends artwork
  through standalone Chromium and back to an independent agent.
- The [offscreen renderer](../../tests/agent/viewport.py) compares unchanged
  CPU output after viewport renders and checks cancellation. The Linux
  release test uses Mesa. For a machine without a suitable renderer,
  `--no-device` checks that a structured failure leaves the session usable.
- [History cost](../../tests/agent/history_cost.py) measures resident memory
  and interactive edit latency for an anchored scene. Immutable objects are
  shared across revisions. Edits take ownership only of changed data.

These checks use a mouse or synthesized events. Actual tablet hardware and
native Windows and Apple silicon hosts require separate coverage.
