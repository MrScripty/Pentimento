//! Shows on objects how their surface takes light: reflections, light that spreads
//! below the surface, and light that comes through thin sheets.
//!
//! [`painting::shading`] holds what the layers of an object say about that, and
//! [`OwnSurface`] what the object has below them. Both reach the shaders through the
//! standard material, so that every mesh, copy and tool keeps the material it has. What
//! is the same everywhere is a few numbers there. Only what changes from place to place
//! gets a texture, whose tiles are described at [`Packing`].
//!
//! The numbers go into fields that the engine keeps for depth maps, and
//! [`crate::look`] teaches its shaders to read them, see `look/scattering`. Without
//! that, only the strength of reflections is shown.

use bevy::asset::RenderAssetUsages;
use bevy::pbr::ParallaxMappingMethod;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use painting::procedural::{EvenLook, MaterialGraph, Program};
use painting::shading::{LONGEST, Misfit, ORDINARY, Packing, Property, Shades, Survey};
use painting::spare::Spare;
use painting::threads;
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{MeshPaintTexture, MeshPaintingResource, Region, copy_region};
use crate::painting_system::{DirtyTileUpload, DirtyTileUploadBuffer, WholeUpload};

/// How the surface of an object takes light below its paint.
#[derive(Component, Clone, Debug, PartialEq)]
pub(crate) struct OwnSurface {
    pub graph: Arc<MaterialGraph>,
    pub shades: Shades,
}

impl OwnSurface {
    /// Read a graph for an object as a whole, with the values that the object's material
    /// takes from it.
    pub fn read(graph: &serde_json::Value) -> Result<(Self, EvenLook), String> {
        let graph = MaterialGraph::deserialize(graph)
            .map_err(|e| format!("This material cannot be read: {e}"))?;
        Self::of(graph)
    }
    pub fn of(graph: MaterialGraph) -> Result<(Self, EvenLook), String> {
        let program = Program::material(&graph).map_err(|e| e.to_string())?;
        let look = program.even().ok_or(
            "The surface of a whole object is the same everywhere. For patterns, masks or \
             height, switch to Paint and add this material as a layer.",
        )?;
        let own = Self {
            graph: Arc::new(graph),
            shades: look.shading.unwrap_or(ORDINARY),
        };
        Ok((own, look))
    }
}

/// What the renderer can show.
#[derive(Resource, Clone, Copy, Debug)]
pub(crate) struct Abilities {
    /// Whether its shaders read more than reflections.
    pub scatters: bool,
    /// Most texels along the side of a texture.
    pub largest: u32,
}

impl Default for Abilities {
    fn default() -> Self {
        Self {
            scatters: false,
            largest: 8192,
        }
    }
}

/// The fields of the material that carry it. The shader reads them in `surface.wesl`.
#[derive(Clone, Debug, PartialEq)]
struct Fields {
    reflectance: f32,
    through: f32,
    transmission: f32,
    /// Metres.
    thickness: f32,
    texture: Option<Handle<Image>>,
    /// Metres.
    longest: f32,
    /// Four bytes: the amount that spreads, or which tiles there are, and how far red,
    /// green and blue go as shares of the longest.
    method: ParallaxMappingMethod,
    /// Three bytes: roots of the colour on the far side.
    far: f32,
    glow: f32,
}

fn byte(value: f32) -> u32 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u32
}
fn bytes(first: u32, rest: [f32; 3]) -> u32 {
    let [r, g, b] = rest.map(byte);
    first << 24 | r << 16 | g << 8 | b
}

impl Fields {
    fn of(material: &StandardMaterial) -> Self {
        Self {
            reflectance: material.reflectance,
            through: material.diffuse_transmission,
            transmission: material.specular_transmission,
            thickness: material.thickness,
            texture: material.depth_map.clone(),
            longest: material.parallax_depth_scale,
            method: material.parallax_mapping_method,
            far: material.max_parallax_layer_count,
            glow: material.lightmap_exposure,
        }
    }
    fn put(self, material: &mut StandardMaterial) {
        material.reflectance = self.reflectance;
        material.diffuse_transmission = self.through;
        material.specular_transmission = self.transmission;
        material.thickness = self.thickness;
        material.depth_map = self.texture;
        material.parallax_depth_scale = self.longest;
        material.parallax_mapping_method = self.method;
        material.max_parallax_layer_count = self.far;
        material.lightmap_exposure = self.glow;
    }
    /// An ordinary material.
    fn plain(reflectance: f32) -> Self {
        Self {
            reflectance,
            ..Self::of(&StandardMaterial::default())
        }
    }
    /// The same everywhere.
    fn even(shades: &Shades) -> Self {
        let reflectance = shades[Property::Reflections as usize];
        let packing = Packing::even(shades);
        if !packing.matters() {
            return Self::plain(reflectance);
        }
        let amount = shades[Property::Scatter as usize];
        let glow = match packing.glows {
            true => (shades[Property::Glow as usize] / amount).min(1.0),
            false => 0.0,
        };
        // The existing uniform holds nonnegative skin glow. A negative value
        // encodes four six-bit weights exactly in the 24 significant bits of f32.
        // Patterned finishes use a separate RGBA tile instead.
        let [transmission, coat, emission, sheen] = Property::FINISH.map(|p| shades[p as usize]);
        let glow = if packing.finish {
            let packed = [coat, emission, sheen, glow]
                .into_iter()
                .fold(0u32, |word, value| {
                    (word << 6) | (value.clamp(0.0, 1.0) * 63.0).round() as u32
                });
            -((packed + 1) as f32)
        } else {
            glow
        };
        Self {
            transmission,
            through: match packing.sheets {
                true => shades[Property::Through as usize],
                false => 0.0,
            },
            glow,
            ..Self::packed(&packing, reflectance, byte(amount), None)
        }
    }
    /// With a texture for what changes from place to place.
    fn textured(packing: &Packing, texture: Handle<Image>) -> Self {
        let tiles = u32::from(packing.reach.is_none())
            | u32::from(packing.through.is_none()) << 1
            | u32::from(packing.finish) << 2;
        Self {
            through: f32::from(u8::from(packing.sheets)),
            transmission: f32::from(u8::from(packing.transmits)),
            glow: f32::from(u8::from(packing.glows)),
            // The texture has the strength of reflections.
            ..Self::packed(packing, 1.0, tiles, Some(texture))
        }
    }
    fn packed(
        packing: &Packing,
        reflectance: f32,
        first: u32,
        texture: Option<Handle<Image>>,
    ) -> Self {
        let [r, g, b, share] = packing.through.unwrap_or([1.0; 4]);
        Self {
            reflectance,
            through: 0.0,
            transmission: 0.0,
            thickness: packing.thickest * share * LONGEST,
            texture,
            longest: packing.longest * LONGEST,
            method: ParallaxMappingMethod::Relief {
                max_steps: bytes(first, packing.reach.unwrap_or_default()),
            },
            far: bytes(0, [r, g, b].map(f32::sqrt)) as f32,
            glow: 0.0,
        }
    }
}

/// A white, dull material of one kind of surface.
#[cfg(all(test, feature = "atmosphere"))]
pub(crate) fn dressed(shades: &Shades) -> StandardMaterial {
    let mut material = StandardMaterial {
        perceptual_roughness: 1.0,
        ..default()
    };
    Fields::even(shades).put(&mut material);
    material
}

/// How much light goes through an object that is a thin sheet everywhere, and in which
/// linear colour.
pub(crate) fn sheet(material: &StandardMaterial) -> Option<(f32, [f32; 3])> {
    let ParallaxMappingMethod::Relief { .. } = material.parallax_mapping_method else {
        return None;
    };
    let even = material.depth_map.is_none() && material.diffuse_transmission > 0.0;
    let far = material.max_parallax_layer_count as u32;
    let root = |shift: u32| f32::from((far >> shift) as u8) / 255.0;
    even.then(|| {
        let color = [root(16), root(8), root(0)].map(|c| c * c);
        (material.diffuse_transmission, color)
    })
}

/// Whether light spreads below what this material covers, and whether it shines through
/// thin parts there.
#[cfg(feature = "atmosphere")]
pub(crate) fn scatters(material: &StandardMaterial) -> Option<bool> {
    let ParallaxMappingMethod::Relief { max_steps } = material.parallax_mapping_method else {
        return None;
    };
    // The first byte only is an amount without a texture. With one, nothing spreads if
    // the longest reach is none.
    let some = material.depth_map.is_some() || max_steps >> 24 > 0;
    let solid = matches!(
        material.alpha_mode,
        AlphaMode::Opaque | AlphaMode::Mask(_) | AlphaMode::AlphaToCoverage
    );
    let shows = some && solid && !material.unlit && material.parallax_depth_scale > 0.0;
    let glow = material.lightmap_exposure;
    shows.then_some(if glow < 0.0 {
        ((-glow as u32 - 1) & 63) != 0
    } else {
        glow > 0.0
    })
}

/// What an object shows, and what its material had before.
#[derive(Component, Clone, Debug)]
pub(crate) struct ShownShading {
    /// Strength of reflections of the object's own material.
    reflectance: f32,
    fields: Fields,
    /// How the texture is packed, and what lies below its layers.
    sheet: Option<(Packing, Shades)>,
    /// The layers that it shows, and what lies below them. `None` during a stroke.
    of: Option<([u64; 2], Shades)>,
}

impl ShownShading {
    pub(crate) fn image(&self) -> Option<&Handle<Image>> {
        self.fields.texture.as_ref()
    }
    /// The object's own material, without what paint does to it.
    pub(crate) fn unpainted(&self, material: &mut StandardMaterial) {
        Fields::plain(self.reflectance).put(material);
    }
    /// Whether the material still shows what this component says it does.
    pub(crate) fn owns(&self, material: &StandardMaterial) -> bool {
        Fields::of(material) == self.fields
    }
    /// Change the object's own strength of reflections. Returns what the material has
    /// until everything is laid over it anew.
    #[cfg(feature = "atmosphere")]
    pub(crate) fn set_reflectance(&mut self, reflectance: f32) -> f32 {
        self.reflectance = reflectance;
        self.fields.reflectance
    }
    /// What the layers lie on, and how a texture was packed last.
    pub(crate) fn below(&self) -> (f32, Option<Packing>) {
        (self.reflectance, self.sheet.map(|(packing, _)| packing))
    }
}

/// What lies below all layers of an object.
pub(crate) fn ground(own: Option<&OwnSurface>, reflectance: f32) -> Shades {
    let mut shades = own.map_or(ORDINARY, |own| own.shades);
    shades[Property::Reflections as usize] = reflectance.clamp(0.0, 1.0);
    shades
}

/// A finished texture.
pub(crate) struct Sheet {
    pub packing: Packing,
    pub bytes: Vec<u8>,
}

/// What a worker found out for an object, with memory that the card can read.
pub(crate) enum Made {
    /// The same everywhere, which needs no texture.
    Even,
    Sheet {
        sheet: Sheet,
        /// What the layers lay on.
        ground: Shades,
        upload: Option<Arc<WholeUpload>>,
    },
}

/// Results for objects, by their number in the painting engine. Each goes with the
/// layers as they are in this frame.
#[derive(Resource, Default)]
pub(crate) struct MadeShading(pub HashMap<u32, Made>);

/// Texels worked on at a time.
const BAND: usize = 1 << 14;

thread_local! {
    static TEXELS: RefCell<Vec<Shades>> = RefCell::default();
}

/// Lays everything over the texels of a region. `None` if that is not possible now.
pub(crate) type Lay<'a> = &'a (dyn Fn(Region, &mut [Shades]) -> Option<()> + Sync);

/// Do something with each band of a texture, several at a time.
fn in_bands<T: Send>(
    (width, height): (u32, u32),
    lay: Lay,
    work: impl Fn(usize, &[Shades]) -> T + Sync,
) -> Option<Vec<T>> {
    let rows = (BAND as u32 / width).max(1);
    let threads = threads::for_layers(width as usize * height as usize, BAND);
    let done = threads::in_order(threads, height.div_ceil(rows) as usize, |number| {
        let top = number as u32 * rows;
        let region = (0, top, width, rows.min(height - top));
        TEXELS.with_borrow_mut(|texels| {
            texels.clear();
            texels.resize(width as usize * region.3 as usize, ORDINARY);
            lay(region, texels)?;
            Some(work(number, texels))
        })
    });
    done.into_iter().collect()
}

/// Draw the texture of an object. `known` is how the last one was packed.
pub(crate) fn draw(
    size: (u32, u32),
    known: Option<Packing>,
    largest: u32,
    spare: &Spare,
    lay: Lay,
) -> Option<Sheet> {
    let count = size.0 as usize * size.1 as usize;
    let band = (BAND / size.0 as usize).max(1) * size.0 as usize * 4;
    let room = (largest / size.1).max(1) as usize;
    let mut next = known;
    // Three rounds find everything: what there is, what has no place, and the picture.
    for round in 0.. {
        let packing = match next {
            Some(packing) => packing,
            None => {
                let found = in_bands(size, lay, |_, texels| Survey::of(texels))?;
                let whole = found.into_iter().fold(Survey::default(), Survey::and);
                whole.packing()
            }
        };
        let tiles = packing.tiles();
        if tiles > room {
            return None;
        }
        let mut bytes = match tiles {
            1 => spare.byte(count * 4),
            _ => vec![0; count * 4 * tiles],
        };
        let mut parts: Vec<Vec<&mut [u8]>> = Vec::new();
        for tile in bytes.chunks_mut(count * 4) {
            parts.resize_with(count.div_ceil(band / 4), Vec::new);
            for (parts, part) in parts.iter_mut().zip(tile.chunks_mut(band)) {
                parts.push(part);
            }
        }
        // Each belongs to the one thread that takes its number.
        let parts: Vec<_> = parts.into_iter().map(Mutex::new).collect();
        let found = in_bands(size, lay, |number, texels| {
            let mut parts = parts[number].lock().unwrap_or_else(|e| e.into_inner());
            write(&packing, texels, &mut parts);
            (packing.misfit(texels), Survey::of(texels))
        });
        drop(parts);
        let (misfit, survey) = found?.into_iter().fold(
            (Misfit::default(), Survey::default()),
            |(misfit, survey), (m, s)| (misfit.and(m), survey.and(s)),
        );
        let now = survey.packing();
        // What shrank leaves most steps of a byte unused.
        let loose = now.longest * 2.0 < packing.longest
            || now.thickest * 2.0 < packing.thickest
            || now.finish != packing.finish
            || now.transmits != packing.transmits
            || (now.scatters, now.glows, now.sheets)
                != (packing.scatters, packing.glows, packing.sheets);
        let better = if round > 3 {
            None
        } else if misfit.range || loose {
            Some(now)
        } else {
            // Without room for a tile, the same goes for all texels.
            let wide = packing.widened(misfit);
            let fits = [
                wide,
                packing.widened(Misfit {
                    through: false,
                    ..misfit
                }),
            ];
            fits.into_iter()
                .find(|p| p.tiles() <= room && p.tiles() > tiles)
        };
        if better.is_none() {
            return Some(Sheet { packing, bytes });
        }
        if tiles == 1 {
            spare.keep_byte(bytes);
        }
        next = better;
    }
    unreachable!("the loop only ends with a result")
}

/// Write texels into their place in each tile.
fn write(packing: &Packing, texels: &[Shades], tiles: &mut [&mut [u8]]) {
    for (i, shades) in texels.iter().enumerate() {
        let texel = packing.texel(shades);
        for (tile, bytes) in tiles.iter_mut().zip(texel) {
            tile[i * 4..i * 4 + 4].copy_from_slice(&bytes);
        }
    }
}

fn image((width, height): (u32, u32), tiles: usize, bytes: Vec<u8>) -> Image {
    Image::new(
        Extent3d {
            width,
            height: height * tiles as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        bytes,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD,
    )
}

/// Every object that can have shading of its own.
type Objects<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Option<(&'static PaintableMesh, &'static MeshPaintTexture)>,
        &'static MeshMaterial3d<StandardMaterial>,
        Option<&'static OwnSurface>,
        Option<&'static mut ShownShading>,
    ),
    Or<(With<MeshPaintTexture>, With<OwnSurface>, With<ShownShading>)>,
>;

/// Bring the material of every object up to date with its shading.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_shading(
    mut commands: Commands,
    painting: Res<MeshPaintingResource>,
    abilities: Res<Abilities>,
    mut made: ResMut<MadeShading>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut uploads: Option<ResMut<DirtyTileUploadBuffer>>,
    mut objects: Objects,
) {
    let mut made = match made.0.is_empty() {
        true => HashMap::new(),
        false => std::mem::take(&mut made.0),
    };
    for (entity, paint, handle, own, mut shown) in &mut objects {
        let paint = paint.and_then(|(paintable, texture)| {
            let id = paintable.mesh_id;
            Some((
                id,
                texture,
                painting.uv_layers(id)?,
                painting.get_uv_surface(id)?,
            ))
        });
        if paint.is_some_and(|(id, ..)| painting.history_conflicted(id)) {
            continue;
        }
        let paint = paint.filter(|(_, _, layers, _)| layers.document().has_shading());
        if paint.is_none() && own.is_none() {
            if let Some(shown) = &shown {
                if let Some(mut material) = materials.get_mut(&handle.0) {
                    shown.unpainted(&mut material);
                }
                commands.entity(entity).remove::<ShownShading>();
            }
            continue;
        }
        let reflectance = match &shown {
            Some(shown) => shown.reflectance,
            None => match materials.get(&handle.0) {
                Some(material) => material.reflectance,
                None => continue,
            },
        };
        let ground = ground(own, reflectance);
        let before = shown.as_deref();
        // Tools may have given the object another material meanwhile.
        let mut dress = |fields: &Fields| {
            let differs = |m: &StandardMaterial| Fields::of(m) != *fields;
            if materials.get(&handle.0).is_some_and(differs)
                && let Some(mut material) = materials.get_mut(&handle.0)
            {
                fields.clone().put(&mut material);
            }
        };
        // Looking at the layers would keep all of them open.
        let of = paint
            .filter(|(id, ..)| painting.stroke_on(*id).is_none())
            .map(|(_, _, layers, _)| (layers.changes(), ground));
        let is_same = !abilities.is_changed()
            && paint.is_some_and(|(id, texture, _, surface)| {
                let is_still = !texture.needs_full_upload && !surface.has_dirty_tiles();
                is_still && !made.contains_key(&id) && of.is_some()
            });
        if let Some(before) = before.filter(|before| is_same && before.of == of) {
            dress(&before.fields);
            continue;
        }
        let next = match paint {
            Some((id, texture, layers, surface)) => {
                let document = layers.document().apart();
                let object = Painted {
                    id,
                    ground,
                    anew: texture.needs_full_upload,
                    stack: document.stack(),
                    active: layers.at_work(surface.atlas.surface()),
                    surface,
                    painting: &painting,
                };
                object.show(
                    &abilities,
                    before.and_then(|s| Some((s.image()?.clone(), s.sheet?))),
                    made.remove(&id),
                    &mut images,
                    uploads.as_deref_mut(),
                )
            }
            None => Next::Even(ground),
        };
        let (fields, sheet) = match next {
            Next::Same => {
                if let Some(before) = before {
                    dress(&before.fields);
                }
                if let Some(shown) = shown.as_deref_mut().filter(|shown| shown.of != of) {
                    shown.of = of;
                }
                continue;
            }
            Next::Even(shades) if abilities.scatters => (Fields::even(&shades), None),
            Next::Even(shades) => {
                let reflections = shades[Property::Reflections as usize];
                (Fields::plain(reflections), None)
            }
            Next::Sheet(image, packing) => {
                (Fields::textured(&packing, image), Some((packing, ground)))
            }
        };
        let next = ShownShading {
            reflectance,
            fields,
            sheet,
            of,
        };
        dress(&next.fields);
        match shown.as_deref_mut() {
            Some(shown)
                if shown.fields == next.fields
                    && shown.sheet == next.sheet
                    && shown.of == next.of => {}
            Some(shown) => *shown = next,
            None => {
                commands.entity(entity).insert(next);
            }
        }
    }
}

/// What an object shows next.
enum Next {
    Same,
    Even(Shades),
    Sheet(Handle<Image>, Packing),
}

/// An object whose layers have shading.
struct Painted<'a> {
    id: u32,
    ground: Shades,
    /// Whether all of it has to be drawn again.
    anew: bool,
    stack: painting::uv_layers::Stack<'a>,
    /// What brushes made of the active layer, if that is not in the layer yet.
    active: Option<&'a [[f32; 4]]>,
    surface: &'a painting::MeshUvSurface,
    painting: &'a MeshPaintingResource,
}

impl Painted<'_> {
    fn show(
        &self,
        abilities: &Abilities,
        shown: Option<(Handle<Image>, (Packing, Shades))>,
        made: Option<Made>,
        images: &mut Assets<Image>,
        mut uploads: Option<&mut DirtyTileUploadBuffer>,
    ) -> Next {
        let size = self.surface.dimensions();
        let stroke = self.painting.stroke_on(self.id);
        let stroke = stroke.filter(|s| s.style().changes_shading(true) && !s.is_empty());
        let changed = self.anew || self.surface.has_dirty_tiles();
        if stroke.is_none()
            && let Some(sole) = self.stack.sole_shading(self.ground)
        {
            return Next::Even(sole);
        }
        if !abilities.scatters {
            return Next::Even(self.ground);
        }
        let lay = |region: Region, texels: &mut [Shades]| {
            texels.fill(self.ground);
            self.stack.lay_shading(self.active, stroke, region, texels);
            Some(())
        };
        let known = shown.as_ref().map(|(_, (packing, _))| *packing);
        // What a worker made belongs to layers that this texture does not show yet.
        let follows = made.is_none()
            && !self.anew
            && shown
                .as_ref()
                .is_some_and(|(_, (_, below))| *below == self.ground);
        let mut upload = None;
        let sheet = match made {
            Some(Made::Sheet {
                sheet,
                ground,
                upload: ready,
            }) if !changed && ground == self.ground => {
                upload = ready;
                sheet
            }
            _ => {
                if let Some((image, _)) = shown.as_ref().filter(|_| follows) {
                    if !changed {
                        return Next::Same;
                    }
                    let packing = known.expect("a texture is packed somehow");
                    if self.patch(image, &packing, &lay, images, &mut uploads) {
                        return Next::Same;
                    }
                }
                let Some(sheet) = draw(size, known, abilities.largest, &Spare::default(), &lay)
                else {
                    warn_once!(
                        "The shading layers exceed the device texture size. Showing the underlying surface."
                    );
                    return Next::Even(self.ground);
                };
                sheet
            }
        };
        let packing = sheet.packing;
        // The card has room for it already if the last one was as large.
        if let Some((old, (before, _))) = &shown {
            if before.tiles() == packing.tiles()
                && let Some(upload) = upload
                && let Some(uploads) = uploads.as_mut()
                && let Some(image) = images.get_mut_untracked(old.id())
                && image.data.as_ref().map(Vec::len) == Some(sheet.bytes.len())
            {
                image.data = Some(sheet.bytes);
                uploads.replace(old.id(), upload);
                return Next::Sheet(old.clone(), packing);
            }
            if let Some(uploads) = uploads.as_mut() {
                uploads.discard(old.id());
            }
        }
        let image = image(size, packing.tiles(), sheet.bytes);
        Next::Sheet(images.add(image), packing)
    }

    /// Draw the tiles of paint that changed. False if they do not go into the texture.
    fn patch(
        &self,
        image: &Handle<Image>,
        packing: &Packing,
        lay: Lay,
        images: &mut Assets<Image>,
        uploads: &mut Option<&mut DirtyTileUploadBuffer>,
    ) -> bool {
        let (width, height) = self.surface.dimensions();
        let atlas = &self.surface.atlas;
        let regions: Vec<Region> = atlas
            .dirty_tiles()
            .map(|tile| atlas.get_tile_bounds(tile))
            .collect();
        let texels: usize = regions.iter().map(|r| r.2 as usize * r.3 as usize).sum();
        if texels * 2 > width as usize * height as usize {
            return false;
        }
        let tiles = packing.tiles();
        let patches = crate::projection_mapping::in_parallel(regions.len(), |i| {
            let count = regions[i].2 as usize * regions[i].3 as usize;
            let mut texels = vec![ORDINARY; count];
            let _ = lay(regions[i], &mut texels);
            let mut bytes = vec![vec![0; count * 4]; tiles];
            let mut parts: Vec<_> = bytes.iter_mut().map(|b| &mut b[..]).collect();
            write(packing, &texels, &mut parts);
            vec![(regions[i], packing.misfit(&texels), bytes)]
        });
        if patches.iter().any(|(_, misfit, _)| misfit.any()) {
            return false;
        }
        let incremental = uploads.is_some();
        let found = match incremental {
            true => images.get_mut_untracked(image.id()),
            false => images.get_mut(image.id()).map(|image| image.into_inner()),
        };
        let Some(data) = found.and_then(|image| image.data.as_mut()) else {
            return false;
        };
        let mut changed = Vec::new();
        for ((x, y, w, h), _, bytes) in patches {
            for (tile, bytes) in (0..).zip(bytes) {
                let y = y + tile * height;
                copy_region(data, width as usize, (x, y, w, h), &bytes);
                changed.push(DirtyTileUpload {
                    offset: (x, y),
                    size: (w, h),
                    data: Arc::from(bytes),
                });
            }
        }
        if let Some(uploads) = uploads {
            uploads.merge(image.id(), changed);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skin(amount: f32, reach: [f32; 3]) -> Shades {
        let mut shades = ORDINARY;
        shades[Property::Scatter as usize] = amount;
        for (property, reach) in Property::REACH.into_iter().zip(reach) {
            shades[property as usize] = reach * amount;
        }
        shades[Property::Glow as usize] = amount;
        shades
    }

    #[test]
    fn a_material_carries_even_skin_without_a_texture_and_gets_its_own_values_back() {
        let own = StandardMaterial {
            reflectance: 0.3,
            ..default()
        };
        let mut material = own.clone();
        let fields = Fields::even(&skin(0.5, [0.02, 0.01, 0.005]));
        fields.clone().put(&mut material);
        assert!(material.depth_map.is_none());
        assert!((material.parallax_depth_scale - 0.02).abs() < 1.0e-4);
        assert_eq!(material.lightmap_exposure, 1.0);
        let ParallaxMappingMethod::Relief { max_steps } = material.parallax_mapping_method else {
            panic!("the shader looks for this");
        };
        assert_eq!(max_steps, 0x80_ff_80_40);
        let shown = ShownShading {
            reflectance: 0.3,
            fields,
            sheet: None,
            of: None,
        };
        assert!(shown.owns(&material));
        shown.unpainted(&mut material);
        assert!(!shown.owns(&material));
        assert_eq!(Fields::of(&material), Fields::of(&own));
    }

    #[test]
    fn glass_and_sheen_do_not_leak_into_saved_material_fields() {
        let mut shades = ORDINARY;
        shades[Property::Transmission as usize] = 0.8;
        shades[Property::Sheen as usize] = 1.0;
        let fields = Fields::even(&shades);
        assert_eq!(fields.transmission, 0.8);
        assert_eq!(fields.glow, -4033.);
        let mut material = StandardMaterial::default();
        fields.clone().put(&mut material);
        assert_eq!(Fields::of(&material), fields);
        let shown = ShownShading {
            of: None,
            reflectance: 0.5,
            fields,
            sheet: None,
        };
        shown.unpainted(&mut material);
        assert_eq!(Fields::of(&material), Fields::plain(0.5));
    }

    #[test]
    fn an_ordinary_surface_changes_reflections_alone() {
        let mut shades = ORDINARY;
        shades[Property::Reflections as usize] = 0.8;
        let fields = Fields::even(&shades);
        assert_eq!(fields, Fields::plain(0.8));
        assert_eq!(fields.method, ParallaxMappingMethod::Occlusion);
    }

    #[cfg(feature = "atmosphere")]
    #[test]
    fn only_solid_lit_materials_scatter() {
        let mut material = StandardMaterial::default();
        assert_eq!(scatters(&material), None);
        Fields::even(&skin(1.0, [0.02; 3])).put(&mut material);
        assert_eq!(scatters(&material), Some(true));
        material.alpha_mode = AlphaMode::Blend;
        assert_eq!(scatters(&material), None);
        // A leaf lets light through, which spreads nowhere.
        let mut leaf = ORDINARY;
        leaf[Property::Through as usize] = 0.5;
        let mut material = StandardMaterial::default();
        Fields::even(&leaf).put(&mut material);
        assert_eq!(material.diffuse_transmission, 0.5);
        assert_eq!(scatters(&material), None);
    }

    #[test]
    fn a_sheet_gets_the_tiles_it_needs_and_there_is_room_for() {
        let size = (64, 32);
        let near = skin(1.0, [0.02, 0.01, 0.005]);
        let far = skin(1.0, [0.04, 0.04, 0.04]);
        // The right half has another reach, or not.
        let lay = |two: bool| {
            move |(_, _, w, _): Region, texels: &mut [Shades]| {
                for (i, texel) in texels.iter_mut().enumerate() {
                    let right = two && i % w as usize >= 32;
                    *texel = if right { far } else { near };
                }
                Some(())
            }
        };
        let spare = Spare::default();
        let one = draw(size, None, 4096, &spare, &lay(false)).unwrap();
        assert_eq!(one.packing.tiles(), 1);
        assert_eq!(one.bytes.len(), 64 * 32 * 4);
        assert_eq!(one.bytes[..4], [255, 255, 0, 128]);
        // The packing of the last one is no obstacle, in both directions.
        let two = draw(size, Some(one.packing), 4096, &spare, &lay(true)).unwrap();
        assert_eq!(two.packing.tiles(), 2);
        assert!((two.packing.longest - 0.04).abs() < 1.0e-4);
        assert_eq!(two.bytes.len(), 64 * 32 * 4 * 2);
        let second = &two.bytes[64 * 32 * 4..];
        assert_eq!(second[..4], [128, 64, 32, 255]);
        assert_eq!(second[32 * 4..32 * 4 + 4], [255; 4]);
        // Without room for more, one reach has to do.
        let tight = draw(size, None, 32, &spare, &lay(true)).unwrap();
        assert_eq!(tight.packing.tiles(), 1);
        assert!(draw(size, None, 4096, &spare, &|_, _| None).is_none());
    }
}
