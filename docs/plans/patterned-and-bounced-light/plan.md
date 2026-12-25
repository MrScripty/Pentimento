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

## Acceptance

Tests through the real commands with undo and Save/Open, pictures from the renderer that show
the effect against the same scene without it, clippy without new warnings, the Svelte checks,
and a session in the running application by the integration owner.
