# Surfaces as nodes

- Status: Active. Stage 1 is written; its checks are listed under Progress.
- Objective: how an object takes light is made of nodes in the same graphs as its patterns:
  a surface can be skin, a leaf, glass or plain, mixed by any mask, layered, painted and live.
- Base: `b4e7157` on `work/integration`. Integration owner: the main session.

## How it works for the artist

A new kind of link, **Surface**, joins surface nodes to the **Material** node. Every input of
a surface node takes a value or a pattern, as in the rest of the graph.

| Stage | Node | For |
| --- | --- | --- |
| 1 | Standard | Color, roughness, metal, reflections: what a material is today |
| 1 | Skin and wax | Light that spreads below the surface: amount, reach in centimetres, color of the spread light, and thin parts that glow |
| 1 | Thin leaf | Light that passes through: amount, color of the far side |
| 1 | Mix surfaces | One surface to another by a value or mask |
| 2 | Glass, Clear coat, Glow, Velvet | As their names say |

An object can be given such a graph in Object mode too, without entering Paint. A graph
without patterns needs no texture.

## Decisions

- Surface nodes work out properties for each texel, like all other nodes, and one shader of
  the renderer draws them. Graphs are not turned into shader programs: layers, hand-painted
  masks, export and the processor's reference would not work with those, and every edit
  would wait for a compiler. Mixing therefore mixes properties, not finished light. This is
  exact where the inputs are, and close to what an artist expects between two surfaces.
- Light below the surface is real spreading: the diffuse light of such pixels is kept apart,
  blurred by distance on the surface with a diffusion profile, and joined again with
  color. Energy is kept. Translucency alone does not count.
- An older project and a graph without surface nodes look and cost the same as before. New
  textures exist only for properties that are used.
- The processor's evaluator stays the reference, and the graphics card's agrees with it.
- All interfaces keep building; Svelte and egui show the new nodes from the catalog.

- In Object mode only a graph that is the same everywhere is accepted. Another is refused
  with a sentence that points to Paint. Making a layer there silently would give an object a
  texture, a UV layout and a history that nobody asked for.

## Acceptance

Tests at the owning crates, scene tests through the commands with undo and Save/Open,
pictures from the renderer against known cases (a lit edge that bleeds, a sheet lit from
behind, no change of total light, no light across a gap between objects), times at 5 million
faces and 4096 texels, clippy, the Svelte checks, and a session in the running application.
