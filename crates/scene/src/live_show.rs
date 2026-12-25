//! Prepares what a live layer changes on its object, away from the main thread.
//!
//! A finished layer changes every texel of up to three textures. The worker that made
//! it lays it among the other layers and draws those textures whole, while the main
//! thread goes on. All that is left to do then is to exchange them, provided that
//! nothing else changed meanwhile. [`Basis`] tells that. If something did, the layer
//! is laid all the same, and the textures are drawn like after any other change.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::renderer::{RenderDevice, RenderQueue};
use painting::lent::Loan;
use painting::live_layer::{LiveLayer, LivePlanes};
use painting::relief::{Relief, Vertices};
use painting::spare::Spare;
use painting::threads;
use painting::uv_layers::{Stack, UvLayerMeta, UvLayers, UvLayersDocument, UvPaintTarget};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::live_gpu::{Card, LiveCard};
use crate::material_paint::{self, PaintedMaterial};
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{MeshPaintTexture, MeshPaintingResource, Region};
use crate::painted_relief::{self, PaintedRelief};
use crate::painting_system::{DirtyTileUploadBuffer, WholeUpload};

/// Texels that a thread draws at a time. Whoever changes the layers waits for that.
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
    fn glance<T>(&self, stop: &AtomicBool, look: impl Fn(&UvLayersDocument) -> T) -> Option<T> {
        let started = Instant::now();
        loop {
            let loan = self
                .lent
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()?;
            if let Some(seen) = loan.glance(&look) {
                return Some(seen);
            }
            if stop.load(Ordering::Relaxed) || started.elapsed() > PATIENCE {
                return None;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }
}

/// Which textures differ from those that show now.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Changes {
    pub color: bool,
    pub material: bool,
    pub relief: bool,
}

/// The object's own look, and the textures that show its paint.
pub(crate) struct Backdrop {
    is: Look,
    size: (u32, u32),
    base: [f32; 4],
    color: Option<Vec<u8>>,
    material: Option<material_paint::Ground>,
    relief: Option<(painted_relief::Ground, Arc<Relief>, Normals)>,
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
    shape: u64,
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

impl Drawing {
    /// Draw the textures with `planes` laid into the layer. `None` if the layers
    /// changed, or if the object does not show all of these textures yet.
    pub(crate) fn draw(
        &self,
        live: &LiveLayer,
        planes: &LivePlanes,
        spare: &Spare,
        stop: &AtomicBool,
    ) -> Option<Prepared> {
        let (width, height) = self.backdrop.size;
        let count = width as usize * height as usize;
        let rows = (BAND / width as usize).max(1) as u32;
        let back = &*self.backdrop;
        let whole = planes.region == (0, 0, width, height);
        let shown = |stack: Option<Stack>| {
            // A first texture has to be given to the object, which is not done here.
            let [material, relief] = stack?.surface();
            let bound = back.is.textures[0].is_some()
                && (!material || back.material.is_some())
                && (!relief || back.relief.is_some());
            bound.then_some([material, relief])
        };
        let [material, relief] = self.layers.glance(stop, |document| {
            shown(document.stack_with(self.layer, live, planes))
        })??;
        if !whole {
            return None;
        }
        let threads = threads::for_layers(count, BAND);
        // Any band that cannot be drawn spoils all of them.
        let spoiled = AtomicBool::new(false);
        let draw = |bytes: &mut Vec<u8>, band: &(dyn Fn(&Stack, Region, &mut [u8]) + Sync)| {
            let size = rows as usize * width as usize * 4;
            threads::in_bands(threads, bytes, size, |i, out| {
                if spoiled.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed) {
                    return;
                }
                let top = i as u32 * rows;
                let region = (0, top, width, rows.min(height - top));
                let out = Mutex::new(out);
                let drawn = self.layers.glance(stop, |document| {
                    let stack = document.stack_with(self.layer, live, planes)?;
                    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
                    band(&stack, region, &mut out);
                    Some(())
                });
                if drawn.flatten().is_none() {
                    spoiled.store(true, Ordering::Relaxed);
                }
            });
        };
        let mut textures = Vec::new();
        let mut finish = |at: usize, bytes: Vec<u8>| {
            let image = back.is.textures[at].expect("checked above");
            textures.push(Texture {
                image,
                bytes,
                upload: None,
            });
        };
        let mut witness = None;
        if self.changes.color {
            let mut bytes = spare.byte(count * 4);
            draw(&mut bytes, &|stack, region, out| {
                let mut pixels = vec![[0.0; 4]; region.2 as usize * region.3 as usize];
                let start = region.1 as usize * width as usize;
                stack.composite_span(None, start, &mut pixels);
                let own = back.color.as_deref();
                out.copy_from_slice(&crate::uv_layer_scene::display_region(
                    &pixels, back.base, own, width, region,
                ));
            });
            let mut copy = spare.byte(count * 4);
            threads::in_bands(threads, &mut copy, BAND * 4, |i, out| {
                let start = i * BAND * 4;
                out.copy_from_slice(&bytes[start..start + out.len()]);
            });
            witness = Some(copy);
            finish(0, bytes);
        }
        if let (true, true, Some(ground)) = (self.changes.material, material, &back.material) {
            let mut bytes = spare.byte(count * 4);
            draw(&mut bytes, &|stack, region, out| {
                let painted = stack.material_region(None, None, region);
                out.copy_from_slice(&ground.bytes(&painted, region, (width, height)));
            });
            finish(1, bytes);
        }
        if let (true, true, Some((ground, relief, own))) =
            (self.changes.relief, relief, &back.relief)
        {
            let vertices = Vertices {
                normals: &own.0,
                tangents: &own.1,
            };
            let mut bytes = spare.byte(count * 4);
            draw(&mut bytes, &|stack, region, out| {
                let heights = stack.height_region(None, None, relief.reach(region));
                let normals = relief.normals(&vertices, &heights, region);
                ground.write(&normals, region, (width, height), out);
            });
            finish(2, bytes);
        }
        let working = planes.pixels().filter(|_| self.active).map(|pixels| {
            let mut copy = spare.color(count);
            threads::in_bands(threads, &mut copy, BAND, |i, out| {
                let start = i * BAND;
                out.copy_from_slice(&pixels[start..start + out.len()]);
            });
            copy
        });
        if spoiled.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed) {
            return None;
        }
        if let Some(device) = &self.device {
            let uploads = threads::in_order(textures.len(), textures.len(), |i| {
                staged(device, &textures[i].bytes, (width, height)).map(Arc::new)
            });
            for (texture, upload) in textures.iter_mut().zip(uploads) {
                // Without memory for it, the usual way has to do.
                texture.upload = Some(upload?);
            }
        }
        Some(Prepared {
            basis: self.layers.basis.clone(),
            is: back.is.clone(),
            masks_by_paint: live.masks_by_paint(),
            textures,
            witness,
            working,
        })
    }
}

/// Put a picture where the card can read it. `None` if the device refuses.
fn staged(device: &RenderDevice, bytes: &[u8], size: (u32, u32)) -> Option<WholeUpload> {
    use wgpu::{BufferDescriptor, BufferUsages, ErrorFilter};
    let row = size.0 as usize * 4;
    let bytes_per_row = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
    let device = device.wgpu_device();
    let scopes = [ErrorFilter::OutOfMemory, ErrorFilter::Validation]
        .map(|filter| device.push_error_scope(filter));
    let buffer = device.create_buffer(&BufferDescriptor {
        label: Some("live layer picture"),
        size: (bytes_per_row * size.1 as usize) as u64,
        usage: BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    });
    let mut written = false;
    if let Ok(mut view) = buffer.get_mapped_range_mut(..) {
        if bytes_per_row == row {
            view.copy_from_slice(bytes);
        } else {
            for (i, line) in bytes.chunks_exact(row).enumerate() {
                let start = i * bytes_per_row;
                view.slice(start..start + row).copy_from_slice(line);
            }
        }
        written = true;
    }
    buffer.unmap();
    // Every scope has to end, also after an error of the one before it.
    let scopes = scopes.into_iter().rev();
    let errors = scopes.filter_map(|s| bevy::tasks::block_on(s.pop()));
    (written && errors.count() == 0).then_some(WholeUpload {
        buffer,
        bytes_per_row: bytes_per_row as u32,
        size,
    })
}

/// The textures of all painted objects.
#[derive(SystemParam)]
pub(crate) struct Shown<'w, 's> {
    images: ResMut<'w, Assets<Image>>,
    uploads: Option<ResMut<'w, DirtyTileUploadBuffer>>,
    pub(crate) device: Option<Res<'w, RenderDevice>>,
    queue: Option<Res<'w, RenderQueue>>,
    card: ResMut<'w, LiveCard>,
    objects: Query<
        'w,
        's,
        (
            &'static PaintableMesh,
            &'static MeshPaintTexture,
            Option<&'static PaintedMaterial>,
            Option<&'static PaintedRelief>,
        ),
    >,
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
        let (_, texture, material, relief) = all.find(|(p, ..)| p.mesh_id == id)?;
        let (material, relief) = (material.filter(|m| m.bound), relief.filter(|r| r.bound));
        let painted = texture.has_paint && !texture.needs_full_upload;
        let below = material.map(PaintedMaterial::below);
        let ([a, b], own) = below.unwrap_or_default();
        let [r, g, bl, al] = texture.original_base_color;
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
            shape,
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
        let (_, texture, material, relief) = all.find(|(p, ..)| p.mesh_id == id)?;
        let own = texture.original_texture.as_ref();
        let own = own.and_then(|handle| self.images.get(handle)?.data.clone());
        let material = material.filter(|m| m.bound);
        let relief = relief.filter(|r| r.bound).and_then(|r| {
            let vertices = mesh.and_then(painted_relief::vertices)?;
            let own = (vertices.normals.to_vec(), vertices.tangents.to_vec());
            r.relief
                .fits(&vertices)
                .then(|| (r.ground(&self.images), r.relief.clone(), own))
        });
        Some(Arc::new(Backdrop {
            is,
            size,
            base: texture.original_base_color,
            color: own,
            material: material.map(|m| m.ground(&self.images)),
            relief,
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
        let (witness, working) = (prepared.witness, prepared.working);
        if !painting.lay_shown(id, layer, planes, witness, working, spare) {
            return Ok(false);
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
        Ok(true)
    }
}
