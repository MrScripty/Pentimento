# Surface models, January 2027

Dated record of milestone M4. The [plan](../plan.md) holds the current state.

## Stretched highlights, thin films and dispersion

Every object has five new properties, which the editors, projects, glTF files and the agent share: how far and where highlights stretch, a thin film with its index, the index of glass and its dispersion. They are traced on the processor and on the card with one model. Ordinary values cost a project nothing, and old projects open unchanged.

**Stretched highlights** follow `KHR_materials_anisotropy`: GGX with two widths and visible-normal sampling. The direction comes from the texture coordinates, or lies level on objects without any. A rotation turns it.

Light that bounces between the grooves is given back with a table of its own, by the wider width, their ratio, the cosine and the direction along the surface. No single width can stand for two: for widths of 1 and 0.2, a view across the grain returns 51–56% of the light in one bounce and a view along it up to 82%. The best formula with one width was wrong by 17 points.

**Thin films** use the model of Belcour and Barla with the parameters of `KHR_materials_iridescence`. Its formula in glTF takes Schlick's approximation for both sides of the film. A film of almost no thickness then returns 77% at a flat angle where the bare surface returns 35%. Here the outer side follows Fresnel's equations and the difference is below 0.06. The side below keeps Schlick's approximation, because Fresnel's equations need the absorption of a metal.

**Dispersion** follows `KHR_materials_dispersion`. A path through glass picks one wave from red to violet when it enters, and the colors add up to white. Glass without dispersion is traced as before.

## Checks

| Claim | Check | Result |
| --- | --- | --- |
| Stretched highlights are reciprocal and keep the light | White metal and coated plastic in even light, three widths, two directions | Within 2% |
| Films never make light, and agree from both sides of glass | Three thicknesses on plastic, metal and glass | Passed |
| A clear dispersive ball in even light stays white, and a prism parts red from blue | [Glass tests](../../../../crates/renderer/tests/glass.rs) | Passed |
| The card agrees with the processor | [GPU tests](../../../../crates/renderer/src/shot/native/gpu_progressive/tests.rs) on a GeForce RTX 5090 Laptop | Below 0.3% |
| Values survive a project, undo, copies and glTF | Editor tests | Passed |

## Limits

* The viewport of the editor shows stretched highlights only on meshes with tangents, and neither films nor dispersion. The traced view shows all.
* Maps of the new properties in glTF files are left out with a note.
* The index of glass acts with the glass node. Reflections of other surfaces keep their own control.
* The specialized card renderers of the command line refuse these properties.
