# pentimento-egui-ui

The Pentimento workspace drawn with egui inside the Bevy window. It is started with
`./launcher.sh --run --frontend egui` and offers the same work as the Svelte
workspace in `ui/`, which is the reference for arrangement, wording and behavior.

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
| Neutral greys, 12 px text, 26 px controls, options over the object, dock at the right, graph below | default egui look, other arrangement | open |
| Dock hidden when it has nothing to show; panels scroll in small windows | partly | open |
| File: New Project, Open... (Ctrl+O), Save (Ctrl+S), Save As... (Ctrl+Shift+S) | no shortcuts | open |
| File: Import model..., Export model..., Export images..., Save picture... | none | open |
| Edit: Undo and Redo of the mode, Duplicate (Shift+D), Delete (Del) | none | open |
| View: Zoom In, Zoom Out, Frame Object (.) | frame only | open |
| Modes in the middle with hints and keys | yes, at the left | open |
| Depth view switch with the reason when it is not available | yes | open |
| Reset Camera | yes | open |
| Frames per second and time of a frame | none | open |
| Error at the bottom left with Dismiss, ended by the event that settles it | text in the dock | open |
| Notice of a finished file operation for five seconds | none | open |
| Tooltips with name, key and hint after a short wait | hint only | open |
| Add Object at the pointer (Shift+A): seven shapes, Paint canvas, Import model... | window without import | open |
| Tab, Ctrl+Z and the letters of mesh editing reach the renderer unless text is typed | Tab moves the focus | open |

### File dialogs

| Svelte workspace | Before | Now |
| --- | --- | --- |
| New with a question, frozen to the project it was asked about | yes | open |
| Save, Save As, Open by path | yes | open |
| Browse... opens the chooser of the desktop and sends at once; typed path where there is none | none | open |
| Replacing a file that the chooser already asked about | none | open |
| Import a model | none | open |
| Export a model: only selected objects, replace existing files | none | open |
| Choose a panorama | none | open |
| Save a picture: width, height, usual sizes, transparent background, replace | none | open |
| Progress, refusal and end of each operation from its own receipt | New, Save, Open | open |

### Shared controls

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Slider: drag anywhere, click the number to type, stretched ranges, arrow keys, unit | egui slider | open |
| Menus with a value or actions, lines, disabled entries, keyboard | combo box | open |
| Choices side by side, check boxes, sections that fold with notes and actions | partly | open |
| Swatch with hex, hue, saturation and brightness | none | open |
| Color field with saturation and brightness, and hue | egui picker | open |
| Mirror X Y Z, Undo and Redo icons | text buttons | open |

### Object mode

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Material: color, metallic, roughness, reflections, opacity, coat, glow, both sides; hints for none or several objects | none | open |
| Lights: list with show, choose, rename; Point, Spot, Directional, Area | none | open |
| Light settings: color or temperature, intensity, size, cone, soft edge, width, height, shadows | none | open |
| Surroundings: sky and sun with time, sun angle, clouds, haze | five sliders | open |
| Surroundings: studio kinds and panorama with rotation, brightness, show, blur, background | none | open |
| Ground | none | open |
| Camera: exposure, colors, focal length, bloom, depth of field, aperture, focus | none | open |
| Shaded corners with quality and thickness | yes | open |
| Present: turntable of camera or lights, seconds of a turn, save a picture | none | open |

### Paint

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Tools of the catalog with keys and hints | yes | open |
| Paint on the 3D surface or a canvas | yes | open |
| Size, opacity or strength, flow, steady, mirror, blending | yes | open |
| Fill area, tolerance, all layers; gradient shape and fade; picker source; clone hint | yes | open |
| Fill layer menu: color, clear, "Follow the shape" with all its settings | part of the dock | open |
| Adjust menu: eight filters | four | open |
| Adjust menu: height from color, smooth, strength, from sculpted detail, flatten | none | open |
| Texture menu: export and sizes | in the dock | open |
| Brush shelf with samples, own brushes, save, delete | yes | open |
| Brush settings: tip, hardness, spacing, dynamics, pressure | yes | open |
| Two colors, swap (X), hex, palette, recent colors | no palette, no recent | open |
| Shade of a mask: hide, show, share | yes | open |
| Material of a stroke: roughness, metal, height with its mode | part | open |
| Canvas: projection, live projection, preview, size | part | open |
| Object to paint: choose, enable, conflict and refusal notes | yes | open |
| Layers: drag to reorder, rename in place, eye, blend, opacity, locks, mask, merge, duplicate, delete | buttons and one editor | open |
| New material layer with pictures of the materials | names only | open |
| Edit material, Bake to paint, "Working it out..." | bake only | open |
| Masks of a layer: add, reorder, switch, blend, strength, settings, delete, paint where it shows, edit as graph | none | open |

### Material graph

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Pane below the object with a grip, title, close | none | open |
| Nodes with pictures, sockets in the color of their kind, values of open inputs | none | open |
| Links by dragging, lifting, cutting (Ctrl+drag), refusals with their reason | none | open |
| Links from the keyboard | none | open |
| Choose, add to the choice, box select, move, nudge | none | open |
| Pan, zoom at the pointer, Show everything (Home), frame the choice (F) | none | open |
| Add menu with search and groups, at the pointer or where a link was dropped | none | open |
| Duplicate, copy, cut, paste between graphs, delete, select all | none | open |
| Undo and Redo of the graph | none | open |
| Settings: number, toggle, choice, color, ramp, vector, seed, surface; linked inputs; reset | none | open |

### Sculpt

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Tools, radius, strength, smoothing, direction, steady, mirror | yes | open |
| Falloff as pictures, hardness, spacing, relief, facing side, pressure, reset | part | open |
| Brush shelf | yes | open |
| Levels of detail: add, higher, lower, notes | yes | open |
| Detail while sculpting, subdivide, remesh, reduce, mirror the mesh | yes | open |
| Quad remesh with options and guides | none | open |
| Mask: eight actions | six | open |
| Filters of the whole object | yes | open |
| Shading and wireframe | yes | open |

### Edit mesh

| Svelte workspace | Before | Now |
| --- | --- | --- |
| Tools, vertices, edges, faces, see through | yes | open |
| Soft radius, text of the running operation | text only | open |
| Counts, selection, build, merge, remove, surface | yes | open |
| Delete and Merge menus at the pointer with letters | none | open |
| Last operation with its numbers | yes | open |
