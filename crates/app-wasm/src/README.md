# crates/app-wasm/src

## Purpose
This directory contains the WASM entrypoint used when Pentimento runs in Electron or a standalone browser.

## Contents
| File/Folder | Description |
|-------------|-------------|
| `files.rs` | Browser file promises and project operations at frame boundaries. |
| `lib.rs` | WASM app bootstrap and Bevy plugin setup. |
| `bridge.rs` | Custom-event transport between browser JavaScript and Bevy WASM. |

## Problem
The web hosts need Bevy compiled to WASM while keeping the message contract consistent with the native frontends.

## Constraints
- Must target `wasm32-unknown-unknown`.
- Must use browser-compatible event transport instead of native IPC globals.
- Must stay aligned with `crates/ipc`.

## Decision
Expose a minimal WASM app plus a browser-event bridge and keep host-specific Electron code out of this crate.

## Alternatives Rejected
- Embedding Electron-specific logic in the WASM crate: rejected because the shell already owns that boundary.

## Invariants
- Browser-side messaging stays in `bridge.rs`.
- Contract field names remain aligned with the native IPC schema.

## Revisit Triggers
- A host needs streaming or asynchronous file operations.
- The browser bridge requires persistent buffering or replay semantics.

## Dependencies
**Internal:** `crates/ipc`, `crates/scene`, `src-electron`  
**External:** Bevy WASM, wasm-bindgen, web-sys

## Related ADRs
- `ADR-001` active frontends and contract ownership.

## Usage

Follow the [web build and test instructions](../../../docs/releases.md#web-distribution).
