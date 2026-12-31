# The Render page

Light the scene, set its look and watch it path traced on one page. The page is
part of the egui interface. The other interfaces keep these settings in Object
mode until they get the page, too.

Press **F12** or click **Render** at the top. F12 leads back to Object mode.

## The traced view

The view starts coarse, so it follows the camera, and clears up as soon as
nothing changes. You can go on working meanwhile. An edit to an object, light or
the surroundings starts the picture anew. Handles, outlines and the signs of
lights stay on top of it.

| Control | What it does |
| --- | --- |
| **Traced**, **Modeling** (V) | Shows traced light, or the fast view of the other pages. |
| **Pause** | Holds the picture where it is. |
| **Restart** | Copies the scene again and begins anew. |
| **Processor**, **Graphics card** | Chooses what traces. The graphics card finds what the paths meet and the processor does the rest. |
| **Samples** | How many paths go through each pixel until the picture rests. |
| **Resolution** | Traces fewer pixels, which clears up sooner. |

The right end of the line shows the samples and time so far. A scene that cannot
be traced says why at the top of the dock.

These choices belong to the open editor. They are not saved in the project.

## Tools

- **Select and move** works as in Object mode, for lights as well.
- **Region** traces only the part of the view that you drag over. A click, or
  **Trace everything**, goes back to the whole view.
- **Focus** switches the depth of field on and focuses on what you click.
- **Aim light** turns the selected light to the pointer while you drag over the
  scene. Its place stays.
- **Place highlight** moves the selected light so that you see its reflection
  where the pointer is. The light keeps the distance to the surface that it had
  when the drag began. A directional light only turns.

Each drag is one step of undo, and Escape gives it up.

## Lights

Put lights into a **Group** to switch them together. Double-click the name of a
group to rename it. Groups are saved in the project.

The lamp beside a light or group shows it alone. Others join it when you click
their lamps, too. **Show them too** in the surroundings keeps their light.
This holds for the traced view only, ends when you leave the page and never
changes a saved picture. Objects that glow stay visible. A light that is
switched off stays off.

## Snapshots

**+** in **Snapshots** keeps the traced picture together with its lights,
surroundings and exposure. Click a snapshot to see it at the left of a line that
you can drag, with the present picture at the right. The round arrow brings its
light back as one step of undo: lights that you added since are switched off,
and lights that you deleted stay deleted. Objects, materials and the camera do
not change.

There are up to 16 snapshots. They last until you open another project or close
the editor.

## Cameras

**+** in **Saved cameras** keeps the view with its lens in the project. Click a
name to look through it again. The camera symbol gives it the present view.

**Show the frame** in **Picture** darkens what a saved picture does not have at
its sides. A picture is as high as the whole window, so the bars at the top and
bottom of the window cover a little of it.

## The dock

**Picture** has what saved pictures need. Its bounces, seed and noise reduction
also hold for the traced view. Below are the lights, the surroundings, water and
haze, the camera, the material of the selected object with its nodes, and the
turntable. Undo covers all of it as in Object mode.
With a transparent background the traced view has no ground, like the saved
picture.

[What the path tracer follows](getting-started.md#what-the-path-tracer-follows)
lists how light and materials are traced.
