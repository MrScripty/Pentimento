# Sculpting tools

The shelf, names, shortcuts and hints come from `SculptTool::info` in `crates/ipc`. This
page describes what the engine does with them.

## Brush

Every tool keeps its own strength, hardness, falloff, spacing and auto smoothing; Reset
returns them to the defaults of `BrushPreset::of`. The radius is shared. The interfaces
give spacing as a share of the brush diameter, the engine as a share of its radius.

Ctrl, or the subtract switch, reverses a tool for a stroke; both together cancel out.
A drag that begins beside the object sculpts from where it first reaches it.
Shift smooths, and with the Mask tool smooths the mask. Settings changed during a stroke
apply to the next one.

- Clay, Clay strips, Flatten, Fill and Scrape work against the average plane under the
  brush. Clay builds up a flat top. Clay strips has a square tip that turns with the stroke;
  its direction is averaged over half a radius, so the wobble of a hand does not turn it.
- Crease cuts a groove, or raises a ridge when reversed.
- Layer remembers the height of the surface before the stroke, so crossing the stroke
  adds nothing. It forgets it when the stroke ends.
- Grab, Elastic grab, Thumb and Twist take hold where the stroke starts. They measure
  from the original surface, not from the last dab, so moving back undoes the change.
- Elastic grab moves the surface like a rubber body (regularized Kelvinlets, de Goes and
  James 2017), which reaches three radii from the center.
- Snake hook takes the surface along and refines it as it stretches.

Symmetry mirrors each dab across any of the object's axes. A vertex reached by several
images gets the average of their displacements, weighted by their influence, so the
middle is neither doubled nor torn, and a vertex on the plane stays on it. Symmetry does
not make an uneven mesh even; use Symmetrize for that.

The stabilizer pulls the brush behind the cursor on a rope of up to 80 pixels. A pen or
finger gives pressure for the size, the strength or both; a mouse counts as full pressure.

Reliefs are computed, not images. They follow a frame that rolls along the surface with
the stroke, so they do not stretch on steep sides.

Inflate moves along directions averaged over a good part of the brush. Own normals would
turn every unevenness into a crumple. After each dab of Inflate and Blob, places where a
face leans more than 60 degrees away from the surface around it are smoothed, which
removes a fold before later dabs deepen it. A sharp point under the brush gets blunter.

## Mask

Each vertex has a protection from 0 to 1, shown as darkening. It scales the influence of
every other tool and of the filters. Undo, leaving sculpt mode, saving and refinement keep
it. Remeshing and subdividing carry it over. Reducing keeps vertices masked by half or more.

## Density

| Mode | Triangles under the brush |
|------|---------------------------|
| Fixed | stay as they are |
| Screen | are kept near a size on screen, so zooming in adds detail |
| Constant | are kept near an edge length in object units |

## Levels

A level subdivides the object and remembers the coarser surface below it. Page Down and Page
Up, or the arrows of the Levels section, change the shown level. Large forms changed on a low
level carry the detail of the higher ones along, turned with the surface. Forms changed high
arrive low as far as the coarser triangles can show them; the rest stays as detail.

- **Add a level** subdivides the highest level, whichever is shown. Masked areas keep their
  shape.
- **Delete lower** makes the shown level the lowest, **Delete higher** the highest. The shown
  surface stays as it is.

Strokes add no triangles while an object has more than one level, whatever the density mode.
Remesh, Reduce and Mirror build a new surface without levels; a notice says so, and undo
brings the levels back. Filters and masks work on the shown level. Changing the mesh in mesh
edit mode removes the levels.

Paint stays in place, because all levels divide the texture coordinates of the lowest. If
the object has to be unwrapped for painting, the lowest level is unwrapped.

Every change of level is one undo step. Going straight back to the level just left uses the
history instead of adding to it, so looking at another level costs no memory. The engine is
described in `crates/sculpting/src/levels/README.md`.

## Models from other programs

An object needs edges with at most two faces to be sculpted. Where parts of a model only
touch, along an edge or at a point, they get vertices of their own when it is opened. The
shape stays the same, but a stroke over such a place can move the parts away from each
other. A model whose faces disagree about their front side may still be refused.

## Operations

Each operation is one undo step. It works on a copy in the background. The view stays
responsive, while strokes and history wait; `SculptMeshInfo.busy` names what is running.
Leaving sculpt mode abandons it.

The number of faces has no fixed limit. An operation that would need more memory than the
computer has free is refused before it begins, with both amounts; `SculptLevels.max_faces`
tells the interfaces for how many faces there is room now. The numbers of faces and corners
end at about one billion.

- **Subdivide** splits every triangle in four (Loop's scheme, hard edges stay).
- **Remesh** rebuilds the surface on a grid from about the given number of faces. Overlapping
  parts become one, openings are closed.
- **Remesh to quads** rebuilds the surface from about the given number of four-sided faces
  whose edges follow its shape, see below. Parts and openings stay as they are. A part too
  small for about a dozen such faces stays a few triangles.
- **Reduce** takes faces out where the shape needs them least: to a share, or as many as a
  largest distance allows. As **Triangles** it collapses edges by quadric error. As **Quads**
  it takes out rows and single faces of the four-sided faces that are there, after pairing
  triangles, so edge loops go on. Borders, sharp edges and texture seams stay, and masked
  vertices with quads.
- **Symmetrize** cuts the object at the plane and replaces one side by the mirrored other.
- **Filters** smooth, sharpen, inflate, relax or roughen everything outside the mask.

Remesh, Remesh to quads and Symmetrize give an object with paint or a base color texture a
new texture layout in which every triangle has its own texels (`sculpt_mode/layout.rs`). All
layers, masks and the texture are resampled once into it, from the nearest point of the
surface before. Undoing the operation brings the earlier pixels back unchanged. Paint
history starts fresh. An operation is refused if the new surface is too fragmented for one
texture. Other maps of an imported material, such as normal maps, are not moved.

## Four-sided faces and guides

Remesh to quads (`operations/flow`) turns the edges into the directions in which the surface
bends, as strongly as **Follow curvature** says. With **Keep sharp edges**, rows of edges
run along every edge sharper than 40 degrees; fine roughness does not count. **Smaller on
bends** and **Smaller on the mask** shift faces to where they are needed; their number stays
about the same. **Flat faces up to** says how many times as long as the smallest edges those on
flat areas may be. Rows have to end where sizes change, so a wide range costs regularity.
**Smaller at sharp edges** puts finer rows along them.

Instead of a number, a **largest distance** from the original can be wanted, for Reduce too.
The operation then finds the number and the sizes itself and measures the real distance in
both directions. The panel shows what was reached, also if it is more than wanted.

### Trying settings first

With **Live preview** (`sculpt_mode/preview.rs`) the new faces are shown in place of
the surface and follow every change of the settings and guides. The object itself does not
change. All results are made from the same original, never from each other, so trying settings
does not wear the shape down, and applying gives exactly what a single run would. A rough
version comes first, the finished one when no newer settings arrived meanwhile. Reduce has no
rough version.

**Apply this result** makes it the object as one undo step. While nothing else changed the object
since, a new preview starts from the original before that step again and replaces it. **Back
to the original**, undo, another operation, a new or opened project and leaving sculpt mode
end the preview. Sculpting has to wait until then; only guides can be drawn. Saving writes the
original.

While **Draw guides** is on, strokes draw lines on the object instead of sculpting. A row of
edges of the next remesh lies on each line, and the faces beside it turn along with it as far
as **Guide reach** says. Strokes are smoothed lightly. They are mirrored like sculpt strokes,
and a line drawn along the mirror plane is put exactly into it. Ctrl-drag removes the guides
it touches. Undo and redo apply to the guides meanwhile; choosing a sculpt tool or starting a
remesh ends the drawing. Guides stay with the object after sculpt mode, follow the surface
when it is sculpted, and are saved with the project.

The surface stays a triangle mesh in which some triangles are marked as halves of a
four-sided face. The wireframe leaves out the edge between them. Moving vertices keeps the
faces; a stroke that adds or removes triangles dissolves the faces it changes. Subdividing
makes four such faces of each.

## Display

Clay, Wax, Metal and Normals depend on the direction of the surface to the viewer and need
no lights. They and the wireframe belong to the entities that show the chunks. The object's
material is not touched, and both end with sculpt mode.

**Show painted height** adds the height from Paint mode to every one of these looks, in the
way the object's [Painted height](surface_painting.md#displacement) setting says: as light
and shade, or as real shape. It follows strokes, new detail, levels, remeshing and undo.
Strokes still work on the geometry below: the pointer meets the shown surface, and the dab
goes to the point of the geometry that is seen there. The mask, its brushes and all
operations ignore the height, except **Bake into geometry**, which is an operation like
those above.
