# Motion and effects, January 2027

Dated record of milestone M5. The [plan](../plan.md) holds the current state.

## Motion blur

Meshes, skeletons, shape keys and the camera blur while the shutter is open, on the processor and on the card. The shutter is part of the view and of saved scenes.

Each path draws one moment. A pixel therefore sees the shadow, the reflection and the object at the same time. Nothing is drawn for scenes at rest: their pictures keep every random number, and the card compiles them without any code for motion.

The editor samples the clip at the beginning, in the middle and at the end. It adds moments until the straight way between two of them is within 1% of the true one, at most nine.

**Limits** Lamps, canvases, water and haze hold still. Animated objects with material displacement are refused. The boxes of a mesh hold its whole way, so fast objects trace more slowly.

## Checks

| Claim | Check | Result |
| --- | --- | --- |
| A pixel holds an object for the share of time that it covers it | [Motion tests](../../../../crates/renderer/tests/motion.rs) | Passes on both |
| Blur is the average of pictures at single moments, for a mesh, a skeleton and the camera | The same tests, on both devices | Passes |
| Scenes at rest keep their pictures and their speed | The reef before and after | RESULT |
