//! Prepares what a live layer changes on its object, away from the main thread.
//!
//! A finished layer changes every texel of up to four textures. The worker that made
//! it lays it among the other layers and draws those textures whole, while the main
//! thread goes on. All that is left to do then is to exchange them, provided that
//! nothing else changed meanwhile. [`Basis`] tells that. If something did, the layer
//! is laid all the same, and the textures are drawn like after any other change.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use painting::lent::Loan;
use painting::live_layer::{LiveLayer, LivePlanes};
use painting::relief::{Ground, Heights, Relief, Vertices};
use painting::shading::{Packing, Shades};
use painting::spare::Spare;
use painting::threads;
use painting::uv_layers::{UvLayerMeta, UvLayers, UvLayersDocument, UvPaintTarget};
use pentimento_ipc::PaintedHeightView;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::live_gpu::{Card, LiveCard};
use crate::material_paint::{self, PaintedMaterial};
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{MeshPaintTexture, MeshPaintingResource};
use crate::painted_height::{Displaced, PaintedHeight};
use crate::painted_relief::{self, OwnRelief, PaintedRelief};
use crate::painting_system::{DirtyTileUploadBuffer, WholeUpload};
use crate::surface_shading::{self, Abilities, Made, MadeShading, OwnSurface, ShownShading};

/// Texels that a thread draws at a time: few enough to stay in its cache, and as
/// whoever changes the layers waits until they are read.
const BAND: usize = 1 << 14;
/// How long a worker waits for the layers after they changed.
const PATIENCE: Duration = Duration::from_millis(250);

/// What the look of the other layers follows from.
#[derive(Clone, PartialEq)]
pub(crate) struct Basis {
    loaded: u64,
    /// The layer itself with its painted mask, the others with all they show.
    layers: Vec<(UvLayerMeta, u64)>,
}

impl Basis {
    pub(crate) fn of(layers: &UvLayers, layer: u32) -> Self {
        let all = layers.document().layers.iter();
        Self {
            loaded: layers.loaded(),
            layers: all
                .map(|l| {
                    let stamps = layers.stamps(l.meta.id);
                    let own = l.meta.id == layer;
                    (l.meta.clone(), if own { stamps.mask } else { stamps.look })
                })
                .collect(),
        }
    }
}

/// The layers as a worker sees them. The main thread puts them back after a change,
/// as long as it is none that matters.
pub(crate) struct Layers {
    basis: Basis,
    lent: Mutex<Option<Loan<UvLayersDocument>>>,
}

impl Layers {
    pub(crate) fn lend(layers: &UvLayers, layer: u32) -> Self {
        Self {
            basis: Basis::of(layers, layer),
            lent: Mutex::new(Some(layers.lend())),
        }
    }
    /// Lend the layers again, or take them away for good if they look different.
    pub(crate) fn renew(&self, layers: &UvLayers, layer: u32) {
        let mut lent = self.lent.lock().unwrap_or_else(|e| e.into_inner());
        if lent.is_some() {
            *lent = (self.basis == Basis::of(layers, layer)).then(|| layers.lend());
        }
    }
    fn glance<T>(
        &self,
        stop: &AtomicBool,
        mut look: impl FnMut(&UvLayersDocument) -> T,
    ) -> Option<T> {
        let started = Instant::now();
        loop {
            let loan = self
                .lent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()?;
            if let Some(seen) = loan.glance(&mut look) {
                return Some(seen);
            }
            if stop.load(Ordering::Relaxed) || started.elapsed() > PATIENCE {
                return None;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }
}

/// How many results were shown by exchange, for tests that mean this way.
#[cfg(test)]
pub(crate) static EXCHANGED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Which textures differ from those that show now.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Changes {
    pub color: bool,
    pub material: bool,
    pub relief: bool,
    pub shading: bool,
}

/// The object's own look, and the textures that show its paint.
pub(crate) struct Backdrop {
    is: Look,
    size: (u32, u32),
    base: [f32; 4],
    color: Option<Vec<u8>>,
    material: Option<material_paint::Ground>,
    relief: Option<(OwnRelief, Arc<Relief>, Normals)>,
    /// How the texture of the shading was packed when this was made.
    packing: Option<Packing>,
    /// Most texels along a side of a texture.
    largest: u32,
}

/// Normals and tangents of the object's vertices.
type Normals = (Vec<[f32; 3]>, Vec<[f32; 4]>);

/// Tells one backdrop from another.
#[derive(Clone, PartialEq)]
struct Look {
    textures: [Option<AssetId<Image>>; 3],
    /// The object's own textures below them.
    own: [Option<AssetId<Image>>; 3],
    values: [f32; 6],
    /// Place of the relief, which the backdrop keeps, so that no other gets there.
    relief: Option<usize>,
    /// Shown height for each unit of the painted one, and what it lies on. `None` while
    /// height is hidden.
    height: Option<(f32, Ground)>,
    shape: u64,
    /// How the object takes light below its layers, if the renderer shows that.
    shading: Option<Shades>,
}

/// A finished texture: for the asset, and for the card.
struct Texture {
    image: AssetId<Image>,
    bytes: Vec<u8>,
    upload: Option<Arc<WholeUpload>>,
}

/// Everything the object shows with its new layer.
pub(crate) struct Prepared {
    basis: Basis,
    is: Look,
    masks_by_paint: bool,
    textures: Vec<Texture>,
    /// The painted colour again, by which edits from outside are found out.
    witness: Option<Vec<u8>>,
    /// The layer's colour again, for the surface that brushes work on.
    working: Option<Vec<[f32; 4]>>,
    /// How the object takes light. The next system gives it to the object.
    shading: Option<Made>,
}

/// What a worker needs to draw an object.
pub(crate) struct Drawing {
    pub layer: u32,
    pub layers: Arc<Layers>,
    pub backdrop: Arc<Backdrop>,
    pub changes: Changes,
    /// Whether brushes work on this layer's colour.
    pub active: bool,
    pub device: Option<RenderDevice>,
}

/// Memory that the card can read, for each texture that a drawing may change.
pub(crate) struct Stages([Option<WholeUpload>; 3]);

/// The rows of everything a drawing makes that one thread fills.
#[derive(Default)]
struct Band<'a> {
    textures: [Option<&'a mut [u8]>; 3],
    witness: Option<&'a mut [u8]>,
    working: Option<&'a mut [[f32; 4]]>,
}

/// Texels of a band on their way into its textures, kept from band to band.
#[derive(Default)]
struct Texels {
    color: Vec<[f32; 4]>,
    material: Vec<[f32; 4]>,
    height: Option<Heights>,
}
thread_local! {
    static TEXELS: RefCell<Texels> = RefCell::default();
}

/// `count` empty texels.
fn cleared(texels: &mut Vec<[f32; 4]>, count: usize) -> &mut [[f32; 4]] {
    texels.clear();
    texels.resize(count, [0.0; 4]);
    texels
}

impl Drawing {
    /// Make room for the textures. This takes a while and needs no layer, so that it
    /// can be done meanwhile. `None` if there is no memory for them.
    pub(crate) fn stages(&self) -> Option<Stages> {
        let mut stages = [None, None, None];
        let Some(device) = &self.device else {
            return Some(Stages(stages));
        };
        let Changes {
            color,
            material,
            relief,
            ..
        } = self.changes;
        let shown = self.backdrop.is.textures;
        for (i, changes) in [color, material, relief].into_iter().enumerate() {
            if changes && shown[i].is_some() {
                stages[i] = Some(stage(device, self.backdrop.size)?);
            }
        }
        Some(Stages(stages))
    }

    /// Draw the textures with `planes` laid into the layer. `None` if the layers
    /// changed, or if the object does not show all of these textures yet.
    pub(crate) fn draw(
        &self,
        live: &LiveLayer,
        planes: &LivePlanes,
        Stages(mut stages): Stages,
        spare: &Spare,
        stop: &AtomicBool,
    ) -> Option<Prepared> {
        let (width, height) = self.backdrop.size;
        let across = width as usize;
        let count = across * height as usize;
        let back = &*self.backdrop;
        if planes.region != (0, 0, width, height) {
            return None;
        }
        let [material, relief] = self.layers.glance(stop, |document| {
            let stack = document.stack_with(self.layer, live, planes);
            // A first texture has to be given to the object, which is not done here.
            let [material, relief] = stack?.surface();
            let relief = relief && back.is.height.is_some();
            let bound = back.is.textures[0].is_some()
                && (!material || back.material.is_some())
                && (!relief || back.relief.is_some());
            bound.then_some([material, relief])
        })??;
        let changes = [
            self.changes.color,
            self.changes.material && material,
            self.changes.relief && relief,
        ];
        let mut textures = changes.map(|on| on.then(|| spare.byte(count * 4)));
        // By this, edits from outside are found out.
        let mut witness = changes[0].then(|| spare.byte(count * 4));
        let pixels = planes.pixels().filter(|_| self.active);
        let mut working = pixels.map(|_| spare.color(count));

        let (amount, lies_on) = back.is.height.unwrap_or_default();

        let rows = (BAND / across).max(1);
        let size = rows * across;
        let mut bands = Vec::new();
        bands.resize_with(count.div_ceil(size), Band::default);
        for (i, bytes) in textures.iter_mut().enumerate() {
            let parts = bytes.iter_mut().flat_map(|b| b.chunks_mut(size * 4));
            for (band, part) in bands.iter_mut().zip(parts) {
                band.textures[i] = Some(part);
            }
        }
        let parts = witness.iter_mut().flat_map(|b| b.chunks_mut(size * 4));
        for (band, part) in bands.iter_mut().zip(parts) {
            band.witness = Some(part);
        }
        let parts = working.iter_mut().flat_map(|p| p.chunks_mut(size));
        for (band, part) in bands.iter_mut().zip(parts) {
            band.working = Some(part);
        }
        let bands: Vec<_> = bands.into_iter().map(Mutex::new).collect();
        let fill = |number: usize, texels: &mut Texels| {
            let start = number * size;
            let texel_count = size.min(count - start);
            let top = (number * rows) as u32;
            let region = (0, top, width, (texel_count / across) as u32);
            // Each band belongs to the one thread that took its number.
            let mut band = bands[number].lock().unwrap_or_else(|e| e.into_inner());
            if let (Some(out), Some(pixels)) = (&mut band.working, pixels) {
                out.copy_from_slice(&pixels[start..start + texel_count]);
            }
            // The layers are only read here, everything else may take its time.
            self.layers.glance(stop, |document| {
                let stack = document.stack_with(self.layer, live, planes)?;
                if changes[0] {
                    let color = cleared(&mut texels.color, texel_count);
                    stack.composite_span(None, start, color);
                }
                if changes[1] {
                    let material = cleared(&mut texels.material, texel_count);
                    stack.lay_material(None, None, region, material);
                }
                texels.height = back.relief.as_ref().filter(|_| changes[2]).map(|r| {
                    let reach = r.1.reach(region);
                    let mut heights = stack.height_region(None, None, reach);
                    heights.values.iter_mut().for_each(|h| *h *= amount);
                    heights
                });
                Some(())
            })??;
            let whole = (width, height);
            let Band {
                textures: [color, material, relief],
                witness,
                ..
            } = &mut *band;
            if let Some(out) = color {
                let own = back.color.as_deref();
                crate::uv_layer_scene::display_into(
                    &texels.color,
                    back.base,
                    own,
                    width,
                    region,
                    out,
                );
                if let Some(witness) = witness {
                    witness.copy_from_slice(out);
                }
            }
            if let (Some(out), Some(ground)) = (material, &back.material) {
                ground.write(&texels.material, region, whole, out);
            }
            if let (Some(out), Some((below, relief, own)), Some(heights)) =
                (relief, &back.relief, &texels.height)
            {
                let vertices = Vertices {
                    normals: &own.0,
                    tangents: &own.1,
                };
                let normals = relief.normals(&vertices, heights, region, lies_on);
                below.write(&normals, region, whole, out);
            }
            for (bytes, stage) in band.textures.iter().zip(&stages) {
                if let (Some(bytes), Some(stage)) = (bytes, stage) {
                    put(stage, top, bytes)?;
                }
            }
            Some(())
        };
        // Any band that cannot be drawn spoils all of them.
        let spoiled = AtomicBool::new(false);
        let threads = threads::for_layers(count, size);
        threads::in_order(threads, bands.len(), |number| {
            if spoiled.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed) {
                return;
            }
            if TEXELS.with_borrow_mut(|t| fill(number, t)).is_none() {
                spoiled.store(true, Ordering::Relaxed);
            }
        });
        drop(bands);
        if spoiled.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed) {
            return None;
        }
        let mut finished = Vec::new();
        for (i, bytes) in textures.into_iter().enumerate() {
            let Some(bytes) = bytes else {
                continue;
            };
            let upload = stages[i].take().map(Arc::new);
            if let Some(device) = &self.device {
                let upload = upload.as_ref()?;
                guarded(device, || {
                    upload.buffer.unmap();
                    Some(())
                })?;
            }
            finished.push(Texture {
                image: back.is.textures[i].expect("checked above"),
                bytes,
                upload,
            });
        }
        let shading = match back.is.shading.filter(|_| self.changes.shading) {
            Some(ground) => self.draw_shading(live, planes, ground, spare, stop)?,
            None => None,
        };
        Some(Prepared {
            basis: self.layers.basis.clone(),
            is: back.is.clone(),
            masks_by_paint: live.masks_by_paint(),
            textures: finished,
            witness,
            working,
            shading,
        })
    }

    /// How the object takes light with this layer. Nothing inside if no layer says
    /// anything about that.
    fn draw_shading(
        &self,
        live: &LiveLayer,
        planes: &LivePlanes,
        ground: Shades,
        spare: &Spare,
        stop: &AtomicBool,
    ) -> Option<Option<Made>> {
        let simple = self.layers.glance(stop, |document| {
            let stack = document.stack_with(self.layer, live, planes)?;
            Some(match stack.sole_shading(None, ground) {
                _ if !stack.has_shading() => Some(None),
                Some(_) => Some(Some(Made::Even)),
                None => None,
            })
        })??;
        if let Some(done) = simple {
            return Some(done);
        }
        let lay = |region, texels: &mut [Shades]| {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            self.layers.glance(stop, |document| {
                texels.fill(ground);
                let stack = document.stack_with(self.layer, live, planes)?;
                stack.lay_shading(None, None, region, texels);
                Some(())
            })?
        };
        let Backdrop {
            size,
            packing,
            largest,
            ..
        } = *self.backdrop;
        let sheet = surface_shading::draw(size, packing, largest, spare, &lay)?;
        let upload = match &self.device {
            Some(device) => {
                let whole = (size.0, size.1 * sheet.packing.tiles() as u32);
                let stage = stage(device, whole)?;
                put(&stage, 0, &sheet.bytes)?;
                guarded(device, || {
                    stage.buffer.unmap();
                    Some(())
                })?;
                Some(Arc::new(stage))
            }
            None => None,
        };
        Some(Some(Made::Sheet {
            sheet,
            ground,
            upload,
        }))
    }
}

/// Do something with the device. `None` if it reports any error.
fn guarded<T>(device: &RenderDevice, work: impl FnOnce() -> Option<T>) -> Option<T> {
    use wgpu::ErrorFilter;
    let device = device.wgpu_device();
    let scopes = [ErrorFilter::OutOfMemory, ErrorFilter::Validation]
        .map(|filter| device.push_error_scope(filter));
    let done = work();
    // Every scope has to end, also after an error of the one before it.
    let scopes = scopes.into_iter().rev();
    let errors = scopes.filter_map(|s| bevy::tasks::block_on(s.pop()));
    if errors.count() == 0 { done } else { None }
}

/// Memory for a picture that the card can read. `None` if the device refuses.
fn stage(device: &RenderDevice, size: (u32, u32)) -> Option<WholeUpload> {
    use wgpu::{BufferDescriptor, BufferUsages};
    let bytes_per_row = (size.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    guarded(device, || {
        let buffer = device.wgpu_device().create_buffer(&BufferDescriptor {
            label: Some("live layer picture"),
            size: bytes_per_row as u64 * size.1 as u64,
            // Written in place, instead of by way of another buffer.
            usage: BufferUsages::MAP_WRITE | BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        });
        Some(WholeUpload {
            buffer,
            bytes_per_row,
            size,
        })
    })
}

/// Put rows of a picture into that memory, from the row `top` on.
fn put(stage: &WholeUpload, top: u32, bytes: &[u8]) -> Option<()> {
    let (row, gap) = (stage.size.0 as usize * 4, stage.bytes_per_row as usize);
    let start = top as u64 * gap as u64;
    let rows = bytes.len() / row;
    let place = start..start + (rows * gap) as u64;
    let mut view = stage.buffer.get_mapped_range_mut(place).ok()?;
    if row == gap {
        view.copy_from_slice(bytes);
    } else {
        for (i, line) in bytes.chunks_exact(row).enumerate() {
            view.slice(i * gap..i * gap + row).copy_from_slice(line);
        }
    }
    Some(())
}

/// A painted object with everything its layers show on.
type Object = (
    &'static PaintableMesh,
    &'static MeshPaintTexture,
    Option<&'static PaintedMaterial>,
    Option<&'static PaintedRelief>,
    Option<&'static PaintedHeight>,
    Option<&'static mut Displaced>,
    Option<&'static OwnSurface>,
    Option<&'static ShownShading>,
    Option<&'static MeshMaterial3d<StandardMaterial>>,
);

/// The textures of all painted objects.
#[derive(SystemParam)]
pub(crate) struct Shown<'w, 's> {
    images: ResMut<'w, Assets<Image>>,
    uploads: Option<ResMut<'w, DirtyTileUploadBuffer>>,
    pub(crate) device: Option<Res<'w, RenderDevice>>,
    queue: Option<Res<'w, RenderQueue>>,
    card: ResMut<'w, LiveCard>,
    abilities: Res<'w, Abilities>,
    shading: ResMut<'w, MadeShading>,
    materials: Option<Res<'w, Assets<StandardMaterial>>>,
    objects: Query<'w, 's, Object>,
}

impl Shown<'_, '_> {
    /// The graphics card, if it can work layers out.
    pub(crate) fn card(&mut self) -> Option<Arc<Card>> {
        let (device, queue) = (self.device.as_deref()?, self.queue.as_deref()?);
        self.card.of(device, queue)
    }
    pub(crate) fn rest_card(&self) {
        self.card.rest();
    }

    fn look(&self, id: u32, shape: u64) -> Option<Look> {
        let mut all = self.objects.iter();
        let found = all.find(|(p, ..)| p.mesh_id == id)?;
        let (_, texture, material, relief, height, _, surface, shading, handle) = found;
        let hidden = height.is_some_and(|h| h.0.view == PaintedHeightView::Hidden);
        let (material, relief) = (material.filter(|m| m.bound), relief.filter(|r| r.bound));
        let painted = texture.has_paint && !texture.needs_full_upload;
        let below = material.map(PaintedMaterial::below);
        let ([a, b], own) = below.unwrap_or_default();
        let [r, g, bl, al] = texture.original_base_color;
        let reflectance = || match shading {
            Some(shown) => Some(shown.below().0),
            None => Some(self.materials.as_ref()?.get(&handle?.0)?.reflectance),
        };
        let scatters = self.abilities.scatters;
        Some(Look {
            textures: [
                painted.then_some(texture.image_handle.id()),
                material.map(|m| m.image.id()),
                relief.map(|r| r.image.id()),
            ],
            own: [
                texture.original_texture.as_ref().map(Handle::id),
                own.map(Handle::id),
                relief.and_then(|r| r.below()).map(Handle::id),
            ],
            values: [r, g, bl, al, a, b],
            relief: relief.map(|r| Arc::as_ptr(&r.relief) as usize),
            height: (!hidden).then(|| relief.map_or((1.0, Ground::Flat), PaintedRelief::look)),
            shape,
            shading: scatters
                .then(reflectance)
                .flatten()
                .map(|r| surface_shading::ground(surface, r)),
        })
    }

    /// The object's own look, from `known` if that is still right.
    pub(crate) fn backdrop(
        &self,
        id: u32,
        shape: u64,
        size: (u32, u32),
        known: Option<&Arc<Backdrop>>,
        mesh: Option<&Mesh>,
    ) -> Option<Arc<Backdrop>> {
        let is = self.look(id, shape)?;
        if let Some(known) = known.filter(|k| k.is == is && k.size == size) {
            return Some(known.clone());
        }
        let mut all = self.objects.iter();
        let found = all.find(|(p, ..)| p.mesh_id == id)?;
        let (_, texture, material, relief, _, _, _, shading, _) = found;
        let own = texture.original_texture.as_ref();
        let own = own.and_then(|handle| self.images.get(handle)?.data.clone());
        let material = material.filter(|m| m.bound);
        let relief = relief.filter(|r| r.bound).and_then(|r| {
            let vertices = mesh.and_then(painted_relief::vertices)?;
            let own = (vertices.normals.to_vec(), vertices.tangents.to_vec());
            r.relief
                .fits(&vertices)
                .then(|| (r.own(&self.images), r.relief.clone(), own))
        });
        Some(Arc::new(Backdrop {
            is,
            size,
            base: texture.original_base_color,
            color: own,
            material: material.map(|m| m.ground(&self.images)),
            relief,
            packing: shading.and_then(|s| s.below().1),
            largest: self.abilities.largest,
        }))
    }

    /// Exchange the textures of an object for prepared ones together with its layer.
    /// Gives the planes back if something else changed meanwhile.
    pub(crate) fn exchange(
        &mut self,
        painting: &mut MeshPaintingResource,
        (id, layer): (u32, u32),
        planes: LivePlanes,
        prepared: Prepared,
        shape: u64,
        spare: &Spare,
    ) -> Result<bool, LivePlanes> {
        let fits = self.look(id, shape).is_some_and(|now| now == prepared.is)
            && painting.uv_layers(id).is_some_and(|layers| {
                let mut all = layers.document().layers.iter();
                let own = all.find(|l| l.meta.id == layer);
                let live = own.and_then(|l| l.live.as_ref());
                let active = layers.active();
                let works = active.meta.id == layer
                    && active.meta.paint_target == UvPaintTarget::Color
                    && !planes.kept.color
                    && active.is_filled();
                live.is_some_and(|l| l.masks_by_paint() == prepared.masks_by_paint)
                    && (!works || prepared.working.is_some())
                    && Basis::of(layers, layer) == prepared.basis
            })
            && painting.is_at_rest(id)
            && prepared.textures.iter().all(|t| {
                let image = self.images.get(t.image).and_then(|i| i.data.as_ref());
                image.is_some_and(|data| data.len() == t.bytes.len())
            })
            && (self.uploads.is_none()
                || self.device.is_none()
                || prepared.textures.iter().all(|t| t.upload.is_some()));
        if !fits {
            return Err(planes);
        }
        let raised = !planes.kept.height || !planes.kept.mask;
        let (witness, working) = (prepared.witness, prepared.working);
        if !painting.lay_shown(id, layer, planes, witness, working, spare) {
            return Ok(false);
        }
        if let Some(shading) = prepared.shading {
            self.shading.0.insert(id, shading);
        }
        // Geometry that height moves watches the marks of tiles, and there are none.
        let mut all = self.objects.iter_mut();
        if let Some((_, _, _, _, _, Some(mut displaced), ..)) = all.find(|(p, ..)| p.mesh_id == id)
            && raised
        {
            displaced.repaint();
        }
        for texture in prepared.textures {
            // Only the exchanged bytes changed, which the card gets by itself.
            let images = self.images.bypass_change_detection();
            let Some(image) = images.get_mut_untracked(texture.image) else {
                continue;
            };
            if let Some(old) = image.data.replace(texture.bytes) {
                spare.keep_byte(old);
            }
            if let (Some(uploads), Some(upload)) = (&mut self.uploads, texture.upload) {
                uploads.replace(texture.image, upload);
            }
        }
        #[cfg(test)]
        EXCHANGED.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }
}
