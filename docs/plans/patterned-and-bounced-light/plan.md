# Patterned light, water and bounced light

- Status: Active.
- Objective: a scene can show light through water, the water or air itself, and light that
  one object throws onto another.
- Base: `b4e7157` on `work/integration`. Integration owner: the main session.

## Stages

| Stage | Outcome |
| --- | --- |
| 1a. Light pattern | Spot and sun lights shine through a pattern: built-in caustics, or an image file. Size, sharpness, strength, turn and drift |
| 1b. Water and haze | What lies between the camera and the objects takes light away by colour and adds scattered light, with fine particles, and shafts of light where the engine can draw them well |
| 2. Bounced light | The scene's own light is gathered at points in space and lights the objects again |

Light that shines through leaves and skin was part of the first stage. It is left to shader
nodes in the material graphs, which are planned and built elsewhere. This plan changes
neither materials of objects nor their paint.

## Decisions

- Patterns use the engine's textures of lights (`pbr_light_textures`), with an entry of our
  own for each light. Area lights have a shader of their own and point lights need a cube;
  both show no control for it.
- What patterns add to the evaluation of lights are functions of their own in the engine's
  shaders, so that other shading of objects can call them too.
- Bounced light uses the engine's `IrradianceVolume`, which every graphics card can show.
  Ray tracing hardware is not required. It is worked out beside the work and is off at first.
- New project data are optional fields with a default. All interfaces keep building; Svelte
  and egui get every control.

- A net of caustics is the main light of a scene, not a dimmer: its lines are many times
  brighter than an even light, and its average is one. It is kept in high dynamic range.
- Water and haze are worked out for every sample of a pixel from its depth, in linear light,
  after all opaque light and the sky and directly before transparent objects, which leave no
  depth and go through the medium in their own shader. Particles come after the lens and
  before tone mapping. `crates/scene/src/look/medium/README.md` has the reasons.
- Shafts of light are gathered at half the size by a pass of our own. The engine's fog does
  not read patterns of lights and has one density for all colours.

The values that clear water starts from are provisional. The user has not approved a look
for it yet. They are in one place, `Medium::new`.

## Bounced light, before it is written

From reading the engine and our own code; none of it is measured yet.

- Points lie in a grid around the objects. Rays from each go through a tree of
  triangles, on other threads, once changes have settled. What a ray meets is
  lit by the scene's lights with a ray to each, and a ray that meets nothing brings light
  of the surroundings. A pattern of a light counts as its average, which is one for a net.
- The volume then holds the surroundings too, so it takes the place of their soft light and
  nothing is counted twice. Reflections stay as they are.
- `pbr_functions.wesl` leaves the soft light of the surroundings out wherever a camera has
  any volume, also outside of it. Things beyond the grid would turn black, so that line has
  to ask whether a volume was found.
- A point inside an object sees faces from behind. It takes its light from its neighbours.
- A first volume gives every object another program. The camera out of sight in
  `rehearsal.rs` has to draw with one before the scene does.
- `SurfaceMesh` as it is for painting keeps texture coordinates and neighbours, by its fields
  around 100 bytes for each triangle. Light that is stored in a coarse grid needs less: a
  thread first joins corners that lie within a small part of the distance between points,
  and builds the tree from what is left. Colours are averaged with them. Thin leaves have
  to survive this.
- Sculpted objects keep their triangles in chunks and are read from there.
- Changes are told by the meshes, places, materials, lights and surroundings. A new change
  drops the work that is under way, and the last volume stays until the next one is ready.
- Open, to be measured first: time and memory with four million triangles, whether joined
  corners change the light, and leaks through walls thinner than the grid. If one of them
  cannot be made right, the stage ends with a report.

## Acceptance

Tests through the real commands with undo and Save/Open, pictures from the renderer that show
the effect against the same scene without it, clippy without new warnings, the Svelte checks,
and a session in the running application by the integration owner.
