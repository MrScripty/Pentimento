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

## The dock

**Picture** has what saved pictures need. Its bounces, seed and noise reduction
also hold for the traced view. Below are the lights, the surroundings, water and
haze, the camera, the material of the selected object with its nodes, and the
turntable. Undo covers all of it as in Object mode.

[What the path tracer follows](getting-started.md#what-the-path-tracer-follows)
lists how light and materials are traced.
