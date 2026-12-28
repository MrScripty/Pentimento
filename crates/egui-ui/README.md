# pentimento-egui-ui

Pentimento’s primary editor runs in the Bevy window with
`./launcher.sh --run --frontend egui`. Other Rust hosts can embed the
[workspace](examples/embedded.rs) in their own egui event loop. Keep one
runtime per view. Call `runtime.prepare_input(&mut input)` before each egui
pass, even on idle frames, to keep quick clicks on their original targets.
Forward the workspace commands after drawing and honor repaint requests.

The renderer owns the state. Both workspaces send the same `pentimento-ipc` commands
and draw the same reports; nothing here changes a scene, a layer or a brush by itself.
How the source is divided is in [src/README.md](src/README.md), and how the
workspace is laid out and checked is in [WORKSPACE.md](WORKSPACE.md).

## Parity with the Svelte workspace

One row for each control, menu, dialog, shortcut, message and state of the Svelte
workspace. "Before" is what this crate had when the table was written; "Now" is what
it has. A row that is not `yes` says what is different.

### Window, menus and messages

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Neutral greys, 12 px text, 26 px controls, options over the object, dock at the right, graph below | default egui look, other arrangement | yes, with the font of egui, which has one weight |
| Dock hidden when it has nothing to show; panels scroll in small windows | partly | yes |
| File: New Project, Open... (Ctrl+O), Save (Ctrl+S), Save As... (Ctrl+Shift+S) | no shortcuts | yes |
| File: Import model..., Export model..., Export images..., Save picture... | none | yes |
| Edit: Undo and Redo of the mode, Duplicate (Shift+D), Delete (Del) | none | yes |
| View: Zoom In, Zoom Out, Frame Object (.) | frame only | yes |
| Modes in the middle with hints and keys | yes, at the left | yes |
| Depth view switch with the reason when it is not available | yes | yes |
| Reset Camera | yes | yes |
| Frames per second and time of a frame | none | yes |
| Error at the bottom left with Dismiss, ended by the event that settles it | text in the dock | yes |
| Notice of a finished file operation for five seconds | none | yes |
| Tooltips with name, key and hint after a short wait | hint only | yes |
| Add Object at the pointer (Shift+A): seven shapes, Paint canvas, Import model... | window without import | yes |
| Tab, Ctrl+Z and the letters of mesh editing reach the renderer unless text is typed | Tab moves the focus | yes; F6 brings the keyboard to the controls |

### File dialogs

| Svelte workspace | Before | Now |
| --- | --- | --- |
| New with a question, frozen to the project it was asked about | yes | yes |
| Save, Save As, Open by path | yes | yes |
| Browse... opens the chooser of the desktop and sends at once; typed path where there is none | none | yes |
| Replacing a file that the chooser already asked about | none | yes |
| Import a model | none | yes |
| Export a model: only selected objects, replace existing files, and the shape of displaced objects if there are any | none | yes |
| Choose a panorama | none | yes |
| Save a picture: width, height, usual sizes, transparent background, replace | none | yes |
| Progress, refusal and end of each operation from its own receipt | New, Save, Open | yes |

### Shared controls

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Slider: drag anywhere, click the number to type, stretched ranges, arrow keys, unit | egui slider | yes |
| Menus with a value or actions, lines, disabled entries, keyboard | combo box | yes |
| Choices side by side, check boxes, sections that fold with notes and actions | partly | yes |
| Swatch with hex, hue, saturation and brightness | none | yes |
| Color field with saturation and brightness, and hue | egui picker | yes |
| Mirror X Y Z, Undo and Redo icons | text buttons | yes |

### Object mode

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Material: color, metallic, roughness, reflections, opacity, coat, glow, both sides; hints for none or several objects | none | yes |
| Painted height: off, shading or real shape, strength, more triangles; bake with detail, keep the height; what is being worked out | none | yes |
| Lights: list with show, choose, rename; Point, Spot, Directional, Area | none | yes |
| Light settings: color or temperature, intensity, size, cone, soft edge, width, height, shadows; hint for more than 16 shadowed area lights | none | yes |
| Surroundings: sky and sun with time, sun angle, clouds, haze | five sliders | yes |
| Surroundings: studio kinds and panorama with rotation, brightness, show, blur, background | none | yes |
| Ground | none | yes |
| Camera: exposure, colors, focal length, bloom, depth of field, aperture, focus | none | yes |
| Shaded corners with quality and thickness | yes | yes |
| Present: turntable of camera or lights, seconds of a turn, save a picture | none | yes |

### Paint

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Tools of the catalog with keys and hints | yes | yes |
| Paint on the 3D surface or a canvas | yes | yes |
| Size, opacity or strength, flow, steady, mirror, blending | yes | yes |
| Fill area, tolerance, all layers; gradient shape and fade; picker source; clone hint | yes | yes |
| Fill layer menu: color, clear, "Follow the shape" with all its settings | part of the dock | yes |
| Adjust menu: eight filters | four | yes |
| Adjust menu: height from color, smooth, strength, from sculpted detail, flatten | none | yes |
| Texture menu: export and sizes | in the dock | yes |
| Brush shelf with samples, own brushes, save, delete | yes | yes |
| Brush settings: tip, hardness, spacing, dynamics, pressure | yes | yes |
| Two colors, swap (X), hex, palette, recent colors | no palette, no recent | yes |
| Shade of a mask: hide, show, share | yes | yes |
| Material of a stroke: roughness, metal, height with its mode | part | yes |
| Canvas: projection, live projection, preview, size | part | yes |
| Object to paint: choose, enable, conflict and refusal notes | yes | yes |
| Layers: drag to reorder, rename in place, eye, blend, opacity, locks, mask, merge, duplicate, delete | buttons and one editor | yes |
| New material layer with pictures of the materials | names only | yes |
| Edit material, Bake to paint, "Working it out..." | bake only | yes |
| Masks of a layer: add, reorder, switch, blend, strength, settings, delete, paint where it shows, edit as graph | none | yes |
| Painted height, as in object mode | none | yes |

### Material graph

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Pane below the object with a grip, title, close | none | yes |
| Nodes with pictures, sockets in the color of their kind, values of open inputs | none | yes |
| Links by dragging, lifting, cutting (Ctrl+drag), refusals with their reason | none | yes |
| Links from the keyboard | none | yes |
| Choose, add to the choice, box select, move, nudge | none | yes |
| Pan, zoom at the pointer, Show everything (Home), frame the choice (F) | none | yes |
| Add menu with search and groups, at the pointer or where a link was dropped | none | yes |
| Duplicate, copy, cut, paste between graphs, delete, select all | none | yes |
| Undo and Redo of the graph | none | yes |
| Settings: number, toggle, choice, color, ramp, vector, seed, surface; linked inputs; reset | none | yes |

### Sculpt

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Tools, radius, strength, smoothing, direction, steady, mirror | yes | yes |
| Falloff as pictures, hardness, spacing, relief, facing side, pressure, reset | part | yes |
| Brush shelf | yes | yes |
| Levels of detail: add, higher, lower, notes, what the memory is enough for | yes | yes |
| Detail while sculpting, subdivide, remesh to at most 100,000,000 faces, reduce, mirror the mesh | yes | yes |
| Quad remesh to at most 5,000,000 faces, with options and guides | none | yes |
| Mask: seven actions | six | yes |
| Filters of the whole object | yes | yes |
| Shading and wireframe | yes | yes |
| Show painted height; its settings and baking, as in object mode | none | yes |

### Edit mesh

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Tools, vertices, edges, faces, see through | yes | yes |
| Soft radius, text of the running operation | text only | yes |
| Counts, selection, build, merge, remove, surface | yes | yes |
| Delete and Merge menus at the pointer with letters | none | yes |
| Last operation with its numbers | yes | yes |

### Known differences

- `bevy_egui` publishes the names of controls to assistive technology only with its
  `accesskit` feature, which on Linux needs packages this workspace does not have. All
  controls have names, and the tests find them by these, but a screen reader does not
  get them yet.
- A stroke ends with Escape in the scene, as in the Svelte workspace. The button for it
  that this crate had is gone.
- `bevy_egui` looks at the modifier keys once in a frame. A chord such as Ctrl+A that is
  pressed and let go within one frame arrives as the plain letter. Hands are slower than
  this, scripts that press keys may not be.
