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
| **Processor**, **Graphics card** | Chooses what traces. A separate graphics card is chosen from the start, because it is many times faster. It needs room for the scene in its memory. If it cannot trace a scene, the processor takes over and the editor says why. Once you choose a device yourself, nothing takes its place. |
| **Samples** | How many paths go through each pixel until the picture rests. |
| **Resolution** | Traces fewer pixels, which clears up sooner. |

The right end of the line shows the samples and time so far. A scene that cannot
be traced says why at the top of the dock.

These choices belong to the open editor. They are not saved in the project.

Saved pictures, animations and jobs in the render queue are traced by the same
device.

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

## Parts of the picture

**Shown part** above the scene shows one part of the traced picture for itself:
colors without light, normals, depth, direct light, indirect light or the noise
that is left. Changing it does not trace anew, also when the picture is
finished. In the depth, near is bright. In the noise, white pixels are off by a
tenth of their brightness or more.

## The Light Mixer

**Open the Light Mixer** traces the view once more and keeps the light of each
source apart. A rough picture is ready after a ninth of the time, and it clears
up while you mix. Lights and groups become brighter, darker, muted or tinted at
once, without tracing again. The surroundings, materials that glow and the
exposure have sliders, too. Click a name for its tint.

**Apply to the lights** gives the lights, the surroundings and the exposure of
the scene the values that you see, as one step of undo. Muted lights are switched
off. Materials that glow keep their strength: change it in the material.

The picture stays the one that was traced. When the scene changes, the panel says
so, and **Trace the lights again** takes the view anew with the same balance. The
picture hides while the camera looks elsewhere. The mixer needs memory for each
light: about 100 bytes for each pixel and light. Closing it frees that memory.

## The render queue

**Save picture…** on this page puts the picture into the **Render queue** unless
you take the check from **Add it to the render queue**. So does **Render
frames…** in the timeline. Jobs run one after another in the background, and you
go on modeling, painting or lighting. Each shows the scene as it was when you
added it. The queue keeps running when you open another page or project. Closing
the editor ends it.

The list shows how far a job is and about how long it still takes. **Pause the
queue** also holds the running job, which goes on where it was. Giving a job up
leaves no file. A job that fails says why, and the next one begins.

## Baking light

Select objects and choose **Bake light onto the selection…** in the queue. Light
maps hold the light that arrives at a surface, without its color, as linear
.exr textures for games. Their values are physical and reach thousands in
sunlight, so the game applies an exposure of its own.

With **Their own** coordinates each object gets a file for the texture coordinates
that it has, which must not overlap. **New, in one file** makes coordinates without overlaps for all
objects together and saves them beside the texture as .json, with three pairs for
each triangle. [Baking diffuse lightmaps](baking.md) describes the values, and
**Directions of light** and **Openness** add the channels described there.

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

## Motion blur

Switch **Motion blur** on in the camera panel and choose how long the shutter stays
open. Half the time between two frames looks like film: 21 ms at 24 frames per second.
The blur shows in the traced view and in saved pictures and frames. The viewport stays
sharp.

Objects that a clip moves or bends are blurred, and so is everything in frames whose
camera moves. The picture of a clip that is paused takes the time around the playhead.
The traced view is a picture of a scene at rest, so orbiting does not blur it.

Lamps, painted canvases, water and haze hold still during a picture. Light maps are
made without blur. An object that is animated can't also be displaced by its material
while the shutter is open.

**Animate the camera…** in the render queue makes frames in which the camera goes
around its target or to a saved camera. **Render frames…** in the timeline offers the
same for a clip, so both can move together. A full turn ends one frame before the
first would repeat, so the frames loop.

With noise reduction on, the frames of an animation are cleaned together, so what is
left of the noise doesn't flicker. More samples go to edges, soft shadows, hair and fog,
and fewer to what is calm anyway. A frame is therefore saved only after the three behind
it are traced.

## Smoke, clouds and fire

Check **Smoke** in the material panel to fill an object with smoke in place of its
surface. Any closed shape can hold it. Color is that of the smoke, and **Glow** makes
fire of it. The smoke shows in traced pictures. In the viewport the object turns
translucent, and its opacity there changes nothing in the picture.

- **Thickness** tells how often light meets a particle within a metre. Fog has less
  than 0.1, a small cloud 10 and more.
- **Billows** sets how deep the valleys between billows are. **Billow size** is that of
  the largest ones as a share of the object, and **Other billows** draws new ones.
- **Soft edges** lets the smoke begin gradually.
- **Direction** says where light goes from a particle. Water droplets send most of it
  straight on, which gives clouds their bright rims against the sun.
- **Smoke detail** is the number of cells along the longest side.

Light is scattered as often as it takes, whatever the limit of bounces is. White smoke
therefore stays white. Objects with smoke may lie in each other and in everything else,
up to 16 of them. They hold still during a picture, even if a clip moves them.

## Hair, fur and grass

Check **Hair** in the material panel to let hair grow on an object. Each strand has the
color that the surface has at its root, so paint the object to give it stripes or spots.
The hair shows in traced pictures. The viewport only shows the object.

- **Strands** is how many there are on the whole object, up to a million.
- **Hair length** is a share of the longest side of the object.
- **Hair thickness** is that at the root in millimetres. Strands get thinner to their
  tips.
- **Droop** lets it hang down. It lies on the surface rather than going through.
- **Curls**, **Tufts** and **Unruly** set how it curls, comes together at the tips and
  differs from strand to strand. **Other hair** draws new ones.
- **Hair roughness** makes the highlights of the strands wider and duller.

Light goes through bright hair from strand to strand. Blond and white hair therefore need
more bounces than other things, 8 or more. Hair goes along with the animation of its
object and is blurred with it. An object that is filled with smoke has none.

## Brushed metal, films and rainbows

The material of an object has four looks that only traced pictures show in full:

- **Brushed** draws highlights out in one direction, as on brushed metal, records
  and hair. **Brush angle** turns that direction. It follows the texture
  coordinates from left to right, or the horizontal on objects without any.
- **Thin film** is a film as thin as the waves of light, like oil on water, a soap
  bubble or heated steel. Its thickness in nanometres decides about the colors:
  200 to 600 give the strongest.
- **Glass index** says how much glass bends light: 1.33 for water, 1.5 for window
  glass, 2.42 for diamond. Glass comes from the nodes of the material.
- **Rainbow** is how far glass spreads white light into colors. It needs more
  samples than clear glass.

glTF files keep all four. Maps of them in a file are left out.

## The dock

**Picture** has what saved pictures need. Its bounces, seed and noise reduction
also hold for the traced view. Below are the lights, the surroundings, water and
haze, the camera, the material of the selected object with its nodes, and the
turntable. Undo covers all of it as in Object mode.
With a transparent background the traced view has no ground, like the saved
picture.

[What the path tracer follows](getting-started.md#what-the-path-tracer-follows)
lists how light and materials are traced.
