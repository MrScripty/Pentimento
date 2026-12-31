# crates/scene/src/render_page

## Purpose
The Render page: a path traced view of the scene that follows edits, and its tools.

## Contents
| File/Folder | Description |
| ----------- | ----------- |
| `mod.rs` | State of the page, its commands, and what the worker has to be told. |
| `worker.rs` | The thread that traces: from coarse to fine, sample by sample, paused or given up. |
| `show.rs` | Lays the picture over the modeling view, with handles on top. |
| `drag.rs` | Drags in the scene that belong to a tool instead of objects. |
| `area.rs` | The part of the window that is traced, and dragging it. |
| `lamps.rs` | Turns the selected light to the pointer, or places it by its highlight. |
| `mixer.rs` | A captured view whose lights are balanced without tracing, and giving the balance to the lights. |
| `snapshots.rs` | Pictures that were kept with their lights and look, and comparing them. |
| `shaders/` | The pass that puts view, picture and handles together. |

## Problem
Tracing takes much longer than a frame, while objects, lights and the camera change at any time.

## Constraints
- Editing never waits for the tracer. Only copying the scene happens between two frames, and it may take a fifth of the time.
- An edit is seen soon, so a new picture starts with few pixels.
- Handles, outlines and signs of lights stay visible.
- Two copies of a large scene may not fit into memory.

## Decision
A worker with threads of its own keeps one prepared scene. The page compares what light depends on, as the bounced light preview does, and sends only what changed: the scene, its lights, or the view. Newer work replaces older work in the inbox.

## Alternatives rejected
- Tracing between frames: the editor stutters with large scenes.
- Keeping the picture of the last camera while orbiting: outlines and handles no longer fit it.

## Dependencies
`export/tracer` copies the scene. `look/watch.rs` tells what changed. `pentimento-renderer` traces.
