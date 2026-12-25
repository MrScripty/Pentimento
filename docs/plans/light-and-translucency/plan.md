# Patterned light, translucent materials and bounced light

- Status: Active.
- Objective: a lit scene can show light through water, leaves and skin that let light
  through, and light that one object throws onto another.
- Base: `b4e7157` on `work/integration`. Integration owner: the main session.

## Stages

| Stage | Outcome |
| --- | --- |
| 1. Light pattern | Spot and sun lights shine through a pattern: built-in caustics, or an image file. Size, sharpness, strength, turn and drift |
| 1. Translucency | An object's material lets light through: amount, colour and depth, so leaves glow against the light and thin parts of a body do |
| 2. Bounced light | The scene's own light is gathered at points in space and lights the objects again |

## Decisions

- Patterns use the engine's `SpotLightTexture` and `DirectionalLightTexture`. Area lights
  have a shader of their own and point lights need a cube; both show no control for it.
- Translucency uses the engine's `diffuse_transmission` with received transmitted shadows. It
  is not a blur of light below the skin, and the interface does not call it that.
- Bounced light uses the engine's `IrradianceVolume`, which every graphics card can show.
  Ray tracing hardware is not required. It is worked out beside the work and is off at first.
- New project data are optional fields with a default. All interfaces keep building; Svelte
  and egui get every control.

## Acceptance

Tests through the real commands with undo and Save/Open, pictures from the renderer that show
the effect against the same scene without it, clippy without new warnings, the Svelte checks,
and a session in the running application by the integration owner.
