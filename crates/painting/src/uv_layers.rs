//! Shared UV authoring layers. Pixels are linear premultiplied RGBA; snapshots
//! preserve every float bit. History contains changed pixel payloads and metadata,
//! never geometry or derived RGBA8 images. Blend functions use straight linear RGB
//! only in the overlap term, then return associated source-over output.
pub use crate::blend::{LayerBlend as UvBlendMode, blend_over as uv_blend_over, over as uv_over};
use crate::lent::{Lent, Loan};
use crate::live_layer::{LiveLayer, LivePlanes, recycle_shading};
use crate::material;
use crate::plane::{Plane, Resting};
use crate::procedural::Region;
use crate::relief::{self, HeightPaint, Heights};
use crate::shading::{self, Shades, Shading, Spread};
use crate::spare::Spare;
use crate::stroke_paint::{ChangedBlock, StrokePaint, StrokeStyle};
use crate::surface::CpuSurface;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

/// Undo memory for one object. Strokes keep only the texels they changed. The last step
/// is kept even if it is larger.
pub const UV_HISTORY_BYTES: usize = 1024 * 1024 * 1024;
pub const UV_HISTORY_ENTRIES: usize = 128;
pub const UV_MAX_SIDE: u32 = crate::constants::MAX_CANVAS_SIZE;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UvPaintTarget {
    #[default]
    Color,
    Mask,
}
impl UvPaintTarget {
    fn is_color(&self) -> bool {
        *self == Self::Color
    }
}
fn is_false(value: &bool) -> bool {
    !*value
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UvLayerMeta {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub locked: bool,
    /// Painting recolours existing paint without adding or removing any.
    #[serde(default, skip_serializing_if = "is_false")]
    pub alpha_lock: bool,
    #[serde(default, skip_serializing_if = "UvBlendMode::is_normal")]
    pub blend_mode: UvBlendMode,
    #[serde(default, skip_serializing_if = "is_false")]
    pub mask_enabled: bool,
    #[serde(default, skip_serializing_if = "UvPaintTarget::is_color")]
    pub paint_target: UvPaintTarget,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UvLayerDocument {
    pub meta: UvLayerMeta,
    /// Left out by [`UvLayersDocument::recipes`] for a layer that a material fills.
    #[serde(default, skip_serializing_if = "Plane::is_empty")]
    pub pixels: Plane<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Plane<f32>>,
    /// Painted roughness and metalness; see [`crate::material`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<Plane<[f32; 4]>>,
    /// Painted height, a length in the object's units; see [`crate::relief`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<Plane<f32>>,
    /// What fills the layer or its mask by itself. The planes it fills lie among
    /// the others and are never edited by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<LiveLayer>,
    /// Where the live part lets the layer show, once it is worked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_mask: Option<Plane<f32>>,
    /// Light below the surface and the like; see [`crate::shading`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shading: Option<Shading>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UvLayersDocument {
    pub width: u32,
    pub height: u32,
    pub seam_padding: u32,
    pub active_layer: u32,
    pub next_id: u32,
    /// Bottom to top. An explicit policy prevents legacy files being reinterpreted.
    pub compositor: String,
    pub layers: Vec<UvLayerDocument>,
}
pub const UV_COMPOSITOR: &str = "linear-premultiplied-normal-v1";
/// Older Normal-only readers reject this policy rather than reinterpret a stack.
pub const UV_BLEND_COMPOSITOR: &str = "linear-premultiplied-separable-v1";
pub const UV_MASK_COMPOSITOR: &str = "linear-premultiplied-masked-separable-v1";
/// Every layer feature, including painted material, height, live layers and the blend
/// modes added after the first four.
pub const UV_FULL_COMPOSITOR: &str = "linear-premultiplied-layers-v2";

/// The oldest policy that describes a stack, so older readers keep what they can.
fn compositor_for(
    modes: impl Iterator<Item = UvBlendMode> + Clone,
    has_mask: bool,
    has_surface: bool,
) -> &'static str {
    if has_surface || modes.clone().any(|m| !m.is_original()) {
        UV_FULL_COMPOSITOR
    } else if has_mask {
        UV_MASK_COMPOSITOR
    } else if modes.clone().any(|m| m != UvBlendMode::Normal) {
        UV_BLEND_COMPOSITOR
    } else {
        UV_COMPOSITOR
    }
}

/// Associated linear brightness; identical gray channels keep their exact bits.
pub fn uv_luminance(p: [f32; 4]) -> f32 {
    if p[0].to_bits() == p[1].to_bits() && p[0].to_bits() == p[2].to_bits() {
        p[0]
    } else {
        0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
    }
}
/// Existing RGBA erase reveals white in a mask; opaque gray decodes exactly.
pub fn uv_mask_coverage(p: [f32; 4]) -> f32 {
    if p[3] == 1. {
        p[0]
    } else if p[3] == 0. {
        1.
    } else {
        (p[0] + (1. - p[3])).clamp(0., 1.)
    }
}
pub fn same_mask_pixels(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.to_bits() == b.to_bits())
}
/// How far a layer shows at each texel, by its masks.
struct Cover<'a> {
    painted: Option<&'a [f32]>,
    /// The painted mask as the brush sees it while it is being painted.
    working: Option<&'a [[f32; 4]]>,
    live: Option<&'a [f32]>,
}
/// A plane of a layer, or the numbers that it gets next. Planes that rest are opened only
/// for those who need them.
#[derive(Clone, Copy)]
enum Source<'a, T> {
    Plane(&'a Plane<T>),
    Next(&'a [T]),
}
impl<'a, T: bytemuck::Pod + Send + Sync> Source<'a, T> {
    fn get(self) -> &'a [T] {
        match self {
            Self::Plane(plane) => plane,
            Self::Next(numbers) => numbers,
        }
    }
    fn len(self) -> usize {
        match self {
            Self::Plane(plane) => plane.len(),
            Self::Next(numbers) => numbers.len(),
        }
    }
}
/// The parts of a layer that decide what it shows.
#[derive(Clone, Copy)]
struct Shown<'a> {
    meta: &'a UvLayerMeta,
    pixels: Source<'a, [f32; 4]>,
    material: Option<Source<'a, [f32; 4]>>,
    height: Option<Source<'a, f32>>,
    mask: Option<Source<'a, f32>>,
    live_mask: Option<Source<'a, f32>>,
    shading: Option<&'a Shading>,
    /// What fills the layer. Whether it shows everywhere takes a while to find out, and
    /// few ask.
    live: Option<&'a LiveLayer>,
}
impl<'a> Shown<'a> {
    fn cover(&self, working: Option<&'a [[f32; 4]]>) -> Cover<'a> {
        Cover {
            painted: self.mask.map(Source::get),
            working,
            live: self.live_mask.map(Source::get),
        }
    }
}
/// Layers from bottom to top as they show together. One of them may already have the
/// planes that it gets next.
pub struct Stack<'a> {
    width: u32,
    active_layer: u32,
    layers: Vec<Shown<'a>>,
}
impl Cover<'_> {
    fn is_whole(&self) -> bool {
        self.painted.is_none() && self.live.is_none()
    }
    #[inline]
    fn at(&self, i: usize) -> f32 {
        let painted = self.painted.map_or(1., |mask| match self.working {
            Some(work) => uv_mask_coverage(work[i]),
            None => mask[i],
        });
        match self.live {
            Some(live) => painted * live[i],
            None => painted,
        }
    }
}
/// Numbers for the colour of a texel, and for its roughness and metal.
const COLOR: usize = 4;
pub(crate) const MATERIAL: usize = 4;

/// Check the extra memory for new paint. Existing planes are already
/// reflected in the host's available memory and may be packed or shared.
pub fn check_room(values: usize) -> Result<(), String> {
    let bytes = values
        .checked_mul(size_of::<f32>())
        .ok_or("Paint size exceeds the address space")?;
    crate::memory::room_for(bytes as u64)
        .map_err(|e| format!("There is not enough memory for this paint. {e}"))
}

/// How much the layers of an object and their undo steps may take.
#[derive(Clone, Copy)]
struct Limits {
    values: usize,
    step: usize,
    history: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            // The aggregate size and all deltas must fit the host's byte counters.
            values: usize::MAX / size_of::<f32>(),
            step: usize::MAX,
            history: UV_HISTORY_BYTES,
        }
    }
}
impl Limits {
    fn check_room(&self, values: usize) -> Result<(), String> {
        match values > self.values {
            true => Err("This object's layers are full. \
                Merge layers or choose a smaller texture size."
                .into()),
            false => Ok(()),
        }
    }
    fn check_step(&self, bytes: usize) -> Result<(), String> {
        match bytes > self.step {
            true => Err("This change is too large to be undone. \
                Choose a smaller texture size first."
                .into()),
            false => Ok(()),
        }
    }
}

/// The next identifier is saved as a u32 and cannot wrap.
fn check_identity(next_id: u32) -> Result<(), String> {
    match next_id >= u32::MAX - 1 {
        true => Err("This object has had too many layers to get another one".into()),
        false => Ok(()),
    }
}

impl UvLayerDocument {
    /// Whether the layer has more than paint and a mask.
    fn has_surface(&self) -> bool {
        self.material.is_some()
            || self.height.is_some()
            || self.live.is_some()
            || self.shading.is_some()
    }
    /// Numbers that this layer holds for each texel.
    pub fn channels(&self) -> usize {
        COLOR
            + usize::from(self.mask.is_some())
            + MATERIAL * usize::from(self.material.is_some())
            + usize::from(self.height.is_some())
            + usize::from(self.live_mask.is_some())
            + self.shading.as_ref().map_or(0, Shading::planes)
    }
    /// Numbers that this layer holds.
    fn values(&self) -> usize {
        match self.is_recipe() {
            true => self.mask.as_ref().map_or(0, |mask| mask.len()),
            false => self.pixels.len().saturating_mul(self.channels()),
        }
    }
    /// Numbers for each texel once `live` fills the layer.
    fn channels_with(&self, live: &LiveLayer) -> usize {
        let own = |laid: bool, has: bool| match live.graph {
            Some(_) => laid,
            None => has,
        };
        let laid = live.laid();
        COLOR
            + usize::from(self.mask.is_some())
            + MATERIAL * usize::from(own(laid.material(), self.material.is_some()))
            + usize::from(own(laid.height, self.height.is_some()))
            + usize::from(!live.is_empty())
            + match (&live.graph, &self.shading) {
                (Some(_), _) => laid.shading,
                (None, own) => own.as_ref().map_or(0, Shading::planes),
            }
    }
    /// Whether the planes that `live` fills are still to be worked out.
    pub fn is_unfinished(&self) -> bool {
        self.live.is_some() && self.live_mask.is_none()
    }
    /// Whether the layer was read from a file that leaves out what a material fills.
    fn is_recipe(&self) -> bool {
        self.is_filled() && self.pixels.is_empty()
    }
    /// The layer without what follows from `live` and everything around the layer.
    fn recipe(&self) -> Self {
        let own = |plane: &Option<Plane<f32>>| plane.clone().filter(|_| !self.is_filled());
        Self {
            meta: self.meta.clone(),
            pixels: match self.is_filled() {
                true => Plane::default(),
                false => self.pixels.clone(),
            },
            mask: self.mask.clone(),
            material: self.material.clone().filter(|_| !self.is_filled()),
            height: own(&self.height),
            live: self.live.clone(),
            live_mask: None,
            shading: self.shading.clone().filter(|_| !self.is_filled()),
        }
    }
    /// Whether a material fills the layer, which leaves only its mask to paint.
    pub fn is_filled(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.graph.is_some())
    }
    /// The painted mask as far as it holds the layer back by itself. A live mask made
    /// with the painted one already holds it.
    fn own_mask(&self, holds: bool) -> Option<&Plane<f32>> {
        self.mask
            .as_ref()
            .filter(|_| self.meta.mask_enabled && !holds)
    }
    fn shown(&self) -> Shown<'_> {
        let live = self.live_mask.as_ref().map(Source::Plane);
        let holds = live.is_some() && self.live.as_ref().is_some_and(LiveLayer::masks_by_paint);
        Shown {
            meta: &self.meta,
            pixels: Source::Plane(&self.pixels),
            material: self.material.as_ref().map(Source::Plane),
            height: self.height.as_ref().map(Source::Plane),
            mask: self.own_mask(holds).map(Source::Plane),
            live_mask: live,
            shading: self.shading.as_ref(),
            live: self.live.as_ref(),
        }
    }
    /// The same with planes that were worked out for `live`, but not laid yet.
    fn shown_with<'a>(&'a self, live: &'a LiveLayer, planes: &'a LivePlanes) -> Shown<'a> {
        let (now, kept) = (self.shown(), planes.kept);
        let filled = live.graph.is_some();
        Shown {
            meta: now.meta,
            pixels: planes.pixels.as_deref().map_or(now.pixels, Source::Next),
            material: match filled && !kept.material {
                true => planes.material.as_deref().map(Source::Next),
                false => now.material,
            },
            height: match filled && !kept.height {
                true => planes.height.as_deref().map(Source::Next),
                false => now.height,
            },
            mask: self.own_mask(live.masks_by_paint()).map(Source::Plane),
            live_mask: match kept.mask {
                true => now.live_mask,
                false => Some(Source::Next(&planes.mask)),
            },
            shading: match filled && !kept.shading {
                true => planes.shading.as_ref(),
                false => now.shading,
            },
            live: Some(live),
        }
    }
    fn cover(&self) -> Cover<'_> {
        self.shown().cover(None)
    }
    fn visible_shading(&self) -> Option<&Shading> {
        self.shading.as_ref().filter(|_| self.meta.visible)
    }
    /// How far the shading covers, if a stroke of this style changes that and it was the
    /// same everywhere until now.
    fn even_shading_under(&self, style: &StrokeStyle) -> Option<f32> {
        let shading = self.shading.as_ref()?;
        let even = shading.coverage.even();
        even.filter(|_| style.changes_shading(true))
    }
    /// Memory an undo step needs to keep the whole layer.
    fn bytes(&self) -> usize {
        self.pixels.len() * 16
            + self.mask.as_ref().map_or(0, |m| m.len() * 4)
            + self.material.as_ref().map_or(0, |m| m.len() * 16)
            + self.height.as_ref().map_or(0, |h| h.len() * 4)
            + self.live_mask.as_ref().map_or(0, |m| m.len() * 4)
            + self.live.as_ref().map_or(0, LiveLayer::bytes)
            + self.shading.as_ref().map_or(0, Shading::bytes)
    }
    pub fn working_pixels(&self) -> Vec<[f32; 4]> {
        match self.meta.paint_target {
            UvPaintTarget::Color => self.pixels.to_vec(),
            UvPaintTarget::Mask => self
                .mask
                .as_ref()
                .expect("validated mask target")
                .iter()
                .map(|&m| [m, m, m, 1.])
                .collect(),
        }
    }
    /// One texel as the brush sees it.
    pub fn working_pixel(&self, i: usize) -> [f32; 4] {
        match (&self.mask, self.meta.paint_target) {
            (Some(mask), UvPaintTarget::Mask) => [mask[i], mask[i], mask[i], 1.],
            _ => self.pixels[i],
        }
    }
    /// Whether a surface that brushes work on holds this layer, or its mask.
    pub fn is_on(&self, surface: &CpuSurface) -> bool {
        let Some(plane) = surface.plane() else {
            return self.apart().working_matches(surface.pixels());
        };
        let is_color = self.meta.paint_target == UvPaintTarget::Color;
        is_color && plane.shares(&self.pixels) || self.apart().working_matches(&plane.apart())
    }
    /// See [`Plane::apart`].
    fn apart(&self) -> Self {
        let mut layer = self.clone();
        layer.pixels = layer.pixels.apart();
        layer.material.iter_mut().for_each(|p| *p = p.apart());
        let values = [&mut layer.mask, &mut layer.height, &mut layer.live_mask];
        let shading = layer.shading.iter_mut().flat_map(Shading::planes_mut);
        for plane in values.into_iter().flatten().chain(shading) {
            *plane = plane.apart();
        }
        layer
    }
    /// Let such a surface show the layer. Nothing is copied before one of them changes.
    pub fn show_on(&self, surface: &mut CpuSurface) {
        surface.show(match (&self.mask, self.meta.paint_target) {
            (Some(_), UvPaintTarget::Mask) => self.working_pixels().into(),
            _ => self.pixels.clone(),
        });
    }
    pub fn working_matches(&self, pixels: &[[f32; 4]]) -> bool {
        match self.meta.paint_target {
            UvPaintTarget::Color => same_uv_pixels(&self.pixels, pixels),
            UvPaintTarget::Mask => self.mask.as_ref().is_some_and(|m| {
                m.len() == pixels.len()
                    && m.iter()
                        .zip(pixels)
                        .all(|(&m, p)| same_uv_pixels(&[[m, m, m, 1.]], &[*p]))
            }),
        }
    }
}
pub fn same_uv_pixels(a: &[[f32; 4]], b: &[[f32; 4]]) -> bool {
    /// Texels that a thread compares at a time.
    const SHARE: usize = 1 << 16;
    let same = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        bytemuck::cast_slice::<_, u8>(a) == bytemuck::cast_slice::<_, u8>(b)
    };
    if a.len() != b.len() || a.len() <= SHARE {
        return same(a, b);
    }
    let shares: Vec<_> = a.chunks(SHARE).zip(b.chunks(SHARE)).collect();
    let threads = crate::threads::for_work(a.len(), SHARE);
    crate::threads::in_order(threads, shares.len(), |i| same(shares[i].0, shares[i].1))
        .into_iter()
        .all(|same| same)
}
pub fn valid_uv_pixels(pixels: &[[f32; 4]], count: usize) -> bool {
    pixels.len() == count
        && pixels
            .iter()
            .all(|p| p[3] == 0. || p[..3].iter().all(|v| *v <= p[3]))
        && pixels
            .iter()
            .flatten()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
}
/// Lay one layer over a picture of the same size.
fn composite_layer(layer: &UvLayerDocument, blend: UvBlendMode, output: &mut [[f32; 4]]) {
    if !layer.meta.visible {
        return;
    }
    let cover = layer.cover();
    for (i, (dst, src)) in output.iter_mut().zip(&*layer.pixels).enumerate() {
        let scale = cover.at(i);
        let source = src.map(|v| v * scale).map(|v| v * layer.meta.opacity);
        *dst = uv_blend_over(source, *dst, blend);
    }
}
/// Whether a plane has this many texels, and all of them pass.
fn holds<T: bytemuck::Pod + Send + Sync>(
    plane: &Plane<T>,
    count: usize,
    valid: impl Fn(&[T]) -> bool + Sync,
) -> bool {
    plane.len() == count && plane.all(valid)
}
fn valid_mask(mask: &Plane<f32>, count: usize) -> bool {
    let valid = |v: &f32| v.is_finite() && (0.0..=1.0).contains(v);
    holds(mask, count, |mask| mask.iter().all(valid))
}
impl UvLayersDocument {
    pub fn validate(&self) -> Result<(), String> {
        let count = (self.width as usize)
            .checked_mul(self.height as usize)
            .ok_or("UV layer dimensions overflow")?;
        if !crate::valid_extent(self.width, self.height)
            || self.seam_padding > self.width.min(self.height)
            || self.layers.is_empty()
            || ![
                UV_COMPOSITOR,
                UV_BLEND_COMPOSITOR,
                UV_MASK_COMPOSITOR,
                UV_FULL_COMPOSITOR,
            ]
            .contains(&self.compositor.as_str())
            || (![UV_MASK_COMPOSITOR, UV_FULL_COMPOSITOR].contains(&self.compositor.as_str())
                && self.layers.iter().any(|l| l.mask.is_some()))
            || (self.compositor != UV_FULL_COMPOSITOR
                && self
                    .layers
                    .iter()
                    .any(|l| l.has_surface() || !l.meta.blend_mode.is_original()))
            || (self.compositor == UV_COMPOSITOR
                && self
                    .layers
                    .iter()
                    .any(|l| l.meta.blend_mode != UvBlendMode::Normal))
            || self.next_id == u32::MAX
        {
            return Err("Invalid or over-limit UV layer dimensions/count/compositor".into());
        }
        let mut ids = HashSet::new();
        for l in &self.layers {
            let is_recipe = l.is_recipe();
            if is_recipe
                && (l.material.is_some()
                    || l.height.is_some()
                    || l.shading.is_some()
                    || l.live_mask.is_some())
            {
                return Err("A UV layer has only a part of what fills it".into());
            }
            if !ids.insert(l.meta.id)
                || l.meta.id >= self.next_id
                || l.meta.name.is_empty()
                || l.meta.name.len() > 256
                || !l.meta.opacity.is_finite()
                || !(0.0..=1.0).contains(&l.meta.opacity)
                || !(is_recipe || holds(&l.pixels, count, |p| valid_uv_pixels(p, p.len())))
                || l.mask.as_ref().is_some_and(|m| !valid_mask(m, count))
                || l.live_mask
                    .as_ref()
                    .is_some_and(|m| l.live.is_none() || !valid_mask(m, count))
                || l.material
                    .as_ref()
                    .is_some_and(|m| !holds(m, count, material::is_valid))
                || l.height
                    .as_ref()
                    .is_some_and(|h| !holds(h, count, relief::is_valid))
                || l.shading.as_ref().is_some_and(|s| !s.is_valid(count))
                || (l.meta.mask_enabled && l.mask.is_none())
                || (l.meta.paint_target == UvPaintTarget::Mask
                    && (!l.meta.mask_enabled || l.mask.is_none()))
            {
                return Err("Invalid UV layer identity, metadata or pixels".into());
            }
            if let Some(live) = &l.live {
                if live.is_empty() {
                    return Err("A live UV layer has nothing to fill it".into());
                }
                live.check()?;
            }
        }
        Limits::default().check_room(self.value_count())?;
        if !ids.contains(&self.active_layer) {
            return Err("Missing active UV layer".into());
        }
        Ok(())
    }
    /// Numbers that all layers hold together, or will hold once materials are worked out.
    pub fn value_count(&self) -> usize {
        let count = (self.width as usize).saturating_mul(self.height as usize);
        let layers = self.layers.iter().map(|l| match &l.live {
            // What it holds from before may be more.
            Some(live) if l.is_unfinished() => {
                let filled = count.saturating_mul(l.channels_with(live));
                filled.max(l.values())
            }
            _ => l.values(),
        });
        layers.fold(0, usize::saturating_add)
    }
    /// Numbers that a file of these layers holds.
    pub fn stored_count(&self) -> usize {
        let layers = self.layers.iter().map(UvLayerDocument::values);
        layers.fold(0, usize::saturating_add)
    }
    /// These layers for a file: without the planes that can be worked out again from the
    /// rest. `keep` names layers whose planes have to stay.
    pub fn recipes(&self, keep: impl Fn(u32) -> bool) -> Self {
        let follows = |l: &UvLayerDocument| l.is_unfinished() || !keep(l.meta.id);
        let layer = |l: &UvLayerDocument| match l.live.is_some() && follows(l) {
            true => l.recipe(),
            false => l.clone(),
        };
        Self {
            compositor: self.compositor.clone(),
            layers: self.layers.iter().map(layer).collect(),
            ..*self
        }
    }
    /// Transfer only the moved texels. Each pair identifies a destination
    /// index in this atlas and its source in the preceding layout.
    pub fn move_texels(&mut self, moves: &[(u32, glam::Vec2)]) -> Result<(), String> {
        use crate::surface_fill::carry_some;
        let count = u64::from(self.width) * u64::from(self.height);
        if moves
            .iter()
            .any(|&(i, uv)| u64::from(i) >= count || !uv.is_finite())
        {
            return Err("A moved texel has an invalid destination or source".into());
        }
        let width = self.width;
        for layer in &mut self.layers {
            // A recipe-only layer still has its painted mask but no color plane.
            if !layer.pixels.is_empty() {
                carry_some(moves, &mut layer.pixels, width, |texel| {
                    let mut texel = [texel];
                    crate::pixel_filter::keep_valid(&mut texel, None);
                    texel[0]
                });
            }
            if let Some(material) = &mut layer.material {
                let valid = |texel| crate::material::over(texel, 1.0, [0.0; 4]);
                carry_some(moves, material, width, valid);
            }
            if let Some(height) = &mut layer.height {
                carry_some(moves, height.as_chunks_mut::<1>().0, width, |height| height);
            }
            let masks = [&mut layer.mask, &mut layer.live_mask];
            let shading = layer.shading.iter_mut().flat_map(Shading::planes_mut);
            for mask in masks.into_iter().flatten().chain(shading) {
                let valid = |[value]: [f32; 1]| [value.clamp(0.0, 1.0)];
                carry_some(moves, mask.as_chunks_mut::<1>().0, width, valid);
            }
        }
        Ok(())
    }
    /// Whether the planes of some layer are still to be worked out.
    pub fn is_unfinished(&self) -> bool {
        self.layers.iter().any(UvLayerDocument::is_unfinished)
    }
    /// Whether some layer lacks even the room for what fills it.
    pub fn has_recipes(&self) -> bool {
        self.layers.iter().any(UvLayerDocument::is_recipe)
    }
    /// Give layers that were read as recipes empty paint until they are worked out.
    pub fn make_room(&mut self) {
        let count = self.width as usize * self.height as usize;
        for layer in self.layers.iter_mut().filter(|l| l.is_recipe()) {
            layer.pixels = Plane::even([0.0; 4], count);
        }
    }
    /// Everything that can rest.
    fn planes(&self) -> impl Iterator<Item = &dyn Resting> {
        self.layers.iter().flat_map(|l| {
            let color = [Some(&l.pixels), l.material.as_ref()].into_iter().flatten();
            let values = [&l.mask, &l.height, &l.live_mask].into_iter().flatten();
            let shading = l.shading.iter().flat_map(Shading::held);
            let color = color.map(|p| p as &dyn Resting);
            color.chain(values.chain(shading).map(|p| p as &dyn Resting))
        })
    }
    /// These layers for a look that leaves those resting that rest. See [`Plane::apart`].
    pub fn apart(&self) -> Self {
        Self {
            compositor: self.compositor.clone(),
            layers: self.layers.iter().map(UvLayerDocument::apart).collect(),
            ..*self
        }
    }
    /// Bytes in memory for the numbers of all layers.
    pub fn held(&self) -> usize {
        self.planes().map(Resting::held).sum()
    }
    /// Whether the numbers of some layer lie open.
    pub fn is_open(&self) -> bool {
        self.planes().any(Resting::is_open)
    }
    /// Make the small form of all numbers that lie open. Any thread can do that for a
    /// copy of the layers.
    pub fn pack(&self) {
        self.planes().for_each(Resting::pack);
    }
    /// Open all numbers, so that nobody has to wait for them later.
    pub fn open(&self) {
        self.planes().for_each(Resting::open);
    }
    /// Keep only the small form where there is one. Looking at a layer opens it again.
    pub fn rest(&mut self) {
        for layer in &mut self.layers {
            layer.pixels.rest();
            layer.material.iter_mut().for_each(|p| _ = p.rest());
            let values = [&mut layer.mask, &mut layer.height, &mut layer.live_mask];
            let shading = layer.shading.iter_mut().flat_map(Shading::planes_mut);
            for plane in values.into_iter().flatten().chain(shading) {
                plane.rest();
            }
        }
    }
    /// Whether any layer has painted roughness or metalness.
    pub fn has_material(&self) -> bool {
        self.layers.iter().any(|l| l.material.is_some())
    }
    /// Whether any layer that shows has shading.
    pub fn has_shading(&self) -> bool {
        let shows = |l: &UvLayerDocument| l.visible_shading().is_some() && l.meta.opacity > 0.;
        self.layers.iter().any(shows)
    }
    /// Whether any layer has painted height.
    pub fn has_height(&self) -> bool {
        self.layers.iter().any(|l| l.height.is_some())
    }
    /// The layers as they show now.
    pub fn stack(&self) -> Stack<'_> {
        self.stack_of(&self.layers)
    }
    fn stack_of<'a>(&self, layers: &'a [UvLayerDocument]) -> Stack<'a> {
        Stack {
            width: self.width,
            active_layer: self.active_layer,
            layers: layers.iter().map(UvLayerDocument::shown).collect(),
        }
    }
    /// The layers as they show once `planes`, which `live` gave, are laid into one of
    /// them. `None` for planes of only a part, or without that layer.
    pub fn stack_with<'a>(
        &'a self,
        id: u32,
        live: &'a LiveLayer,
        planes: &'a LivePlanes,
    ) -> Option<Stack<'a>> {
        let count = self.width as usize * self.height as usize;
        let at = self.layers.iter().position(|l| l.meta.id == id)?;
        let mut stack = self.stack();
        stack.layers[at] = self.layers[at].shown_with(live, planes);
        (planes.region == (0, 0, self.width, self.height)
            && live.graph.is_some() == self.layers[at].is_filled()
            && stack.layers.iter().all(|l| l.pixels.len() == count))
        .then_some(stack)
    }
    /// Height of a rectangle inside the atlas: the sum of all visible layers.
    /// `active` and `stroke` are as in `material_region`.
    pub fn height_region(
        &self,
        active: Option<&[[f32; 4]]>,
        stroke: Option<&StrokePaint>,
        region: Region,
    ) -> Heights {
        self.stack().height_region(active, stroke, region)
    }
    /// Roughness and metalness of a rectangle inside the atlas, over all layers.
    /// `active` is the working surface as in `composite_active`; `stroke` adds the
    /// material of a stroke in progress on the active layer.
    pub fn material_region(
        &self,
        active: Option<&[[f32; 4]]>,
        stroke: Option<&StrokePaint>,
        region: Region,
    ) -> Vec<[f32; 4]> {
        self.stack().material_region(active, stroke, region)
    }
    pub fn composite(&self) -> Vec<[f32; 4]> {
        self.composite_active(None)
    }
    pub fn composite_active(&self, active: Option<&[[f32; 4]]>) -> Vec<[f32; 4]> {
        let mut output = vec![[0.; 4]; self.width as usize * self.height as usize];
        let stack = self.stack();
        let share = self.width as usize * 64;
        let work = output.len() * stack.layers.len();
        let threads = crate::threads::for_work(work, 1 << 16);
        crate::threads::in_bands(threads, &mut output, share, |i, band| {
            stack.composite_span(active, i * share, band);
        });
        output
    }

    /// What the layers under one of them show together.
    pub fn composite_below(&self, id: u32) -> Vec<[f32; 4]> {
        let end = self.layers.iter().position(|l| l.meta.id == id);
        let below = &self.layers[..end.unwrap_or(0)];
        let mut output = vec![[0.; 4]; self.width as usize * self.height as usize];
        let share = self.width as usize * 64;
        let threads = crate::threads::for_work(output.len() * below.len(), 1 << 16);
        let below = self.stack_of(below);
        crate::threads::in_bands(threads, &mut output, share, |i, band| {
            below.composite_span(None, i * share, band);
        });
        output
    }

    /// Composite only the clipped rectangle, packed row-major with no full-atlas
    /// intermediate. `active` is the complete active-layer working surface, as
    /// in `composite_active`. Mask, opacity and blend arithmetic are identical.
    /// Empty or wholly out-of-bounds rectangles return an empty vector.
    pub fn composite_active_region(
        &self,
        active: Option<&[[f32; 4]]>,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Vec<[f32; 4]> {
        let end_x = x.saturating_add(width).min(self.width);
        let end_y = y.saturating_add(height).min(self.height);
        if x >= end_x || y >= end_y {
            return Vec::new();
        }
        let row_width = (end_x - x) as usize;
        let mut output = vec![[0.; 4]; row_width * (end_y - y) as usize];
        let stack = self.stack();
        for (row, dst) in output.chunks_exact_mut(row_width).enumerate() {
            let start = (y as usize + row) * self.width as usize + x as usize;
            stack.composite_span(active, start, dst);
        }
        output
    }

    /// Whether any visible composite alpha is positive, without materializing
    /// an atlas. All supported blends share the same source-over alpha rule.
    pub fn has_visible_paint(&self, active: Option<&[[f32; 4]]>) -> bool {
        self.painted_texel(active, None).is_some()
    }

    /// A texel with paint, as [`UvLayersDocument::has_visible_paint`] means it. Finding one
    /// can mean to look at the whole atlas, so a place where there was some is tried first.
    pub fn painted_texel(
        &self,
        active: Option<&[[f32; 4]]>,
        before: Option<usize>,
    ) -> Option<usize> {
        self.stack().painted_texel(active, before)
    }
}

impl<'a> Stack<'a> {
    fn is_active(&self, l: &Shown, target: UvPaintTarget) -> bool {
        l.meta.id == self.active_layer && l.meta.paint_target == target
    }
    /// How far a layer shows; `active` is as in `composite_active`.
    fn cover(&self, l: &Shown<'a>, active: Option<&'a [[f32; 4]]>) -> Cover<'a> {
        l.cover(active.filter(|_| self.is_active(l, UvPaintTarget::Mask)))
    }
    /// Texel numbers of a rectangle inside the atlas, row by row.
    fn texels(&self, (x, y, width, height): Region) -> impl Iterator<Item = usize> + '_ {
        (y..y + height).flat_map(move |y| {
            let start = y as usize * self.width as usize;
            start + x as usize..start + (x + width) as usize
        })
    }
    /// See [`UvLayersDocument::height_region`].
    pub fn height_region(
        &self,
        active: Option<&'a [[f32; 4]]>,
        stroke: Option<&StrokePaint>,
        region: Region,
    ) -> Heights {
        let mut values = vec![0.; region.2 as usize * region.3 as usize];
        for l in &self.layers {
            let stroke = stroke.filter(|s| {
                self.is_active(l, UvPaintTarget::Color)
                    && s.style().changes_height(l.height.is_some())
            });
            if !l.meta.visible || (l.height.is_none() && stroke.is_none()) {
                continue;
            }
            let cover = self.cover(l, active);
            let height = l.height.map(Source::get);
            let stroke = stroke.map(|s| (s, l.pixels.get()));
            for (dst, i) in values.iter_mut().zip(self.texels(region)) {
                let mut own = height.map_or(0., |h| h[i]);
                if let Some((stroke, pixels)) = stroke {
                    own = if stroke.style().lays_height() {
                        let coverage = stroke.coverage(i as u32);
                        stroke.style().height_after(own, coverage, pixels[i][3])
                    } else {
                        stroke.reworked_height(i as u32).unwrap_or(own)
                    };
                }
                if own != 0. {
                    *dst += own * (cover.at(i) * l.meta.opacity);
                }
            }
        }
        Heights { region, values }
    }
    /// See [`UvLayersDocument::material_region`].
    pub fn material_region(
        &self,
        active: Option<&'a [[f32; 4]]>,
        stroke: Option<&StrokePaint>,
        region: Region,
    ) -> Vec<[f32; 4]> {
        let mut output = vec![[0.; 4]; region.2 as usize * region.3 as usize];
        self.lay_material(active, stroke, region, &mut output);
        output
    }
    /// The same on top of `output`, which has one texel for each of `region`.
    pub fn lay_material(
        &self,
        active: Option<&'a [[f32; 4]]>,
        stroke: Option<&StrokePaint>,
        region: Region,
        output: &mut [[f32; 4]],
    ) {
        for l in &self.layers {
            let stroke = stroke.filter(|s| {
                self.is_active(l, UvPaintTarget::Color)
                    && s.style().changes_material(l.material.is_some())
            });
            if !l.meta.visible || (l.material.is_none() && stroke.is_none()) {
                continue;
            }
            let cover = self.cover(l, active);
            let material = l.material.map(Source::get);
            let stroke = stroke.map(|s| (s, l.pixels.get()));
            for (dst, i) in output.iter_mut().zip(self.texels(region)) {
                let mut own = material.map_or([0.; 4], |m| m[i]);
                if let Some((stroke, pixels)) = stroke {
                    let coverage = stroke.coverage(i as u32);
                    if coverage > 0. {
                        own = stroke.style().material_after(own, coverage, pixels[i][3]);
                    }
                }
                *dst = material::over(own, cover.at(i) * l.meta.opacity, *dst);
            }
        }
    }
    /// Lay the shading of all layers over `output`, which has one texel for each of
    /// `region`. `active` and `stroke` are as in `material_region`.
    pub fn lay_shading(
        &self,
        active: Option<&'a [[f32; 4]]>,
        stroke: Option<&StrokePaint>,
        region: Region,
        output: &mut [Shades],
    ) {
        for l in &self.layers {
            let Some(own) = l.shading.filter(|_| l.meta.visible) else {
                continue;
            };
            let stroke = stroke.filter(|s| {
                self.is_active(l, UvPaintTarget::Color) && s.style().changes_shading(true)
            });
            let cover = self.cover(l, active);
            for (dst, i) in output.iter_mut().zip(self.texels(region)) {
                let left = stroke.map_or(1., |s| 1. - s.coverage(i as u32).clamp(0., 1.));
                let covered = cover.at(i) * l.meta.opacity * own.coverage.at(i) * left;
                if covered > 0. {
                    shading::over(&own.at(i), covered, dst);
                }
            }
        }
    }
    /// Whether any layer that shows has shading.
    pub fn has_shading(&self) -> bool {
        let mut layers = self.layers.iter();
        layers.any(|l| l.shading.is_some() && l.meta.visible && l.meta.opacity > 0.)
    }
    /// The shading of the whole surface over `ground`, if it is the same everywhere.
    pub fn sole_shading(&self, ground: Shades) -> Option<Shades> {
        let mut out = Some(ground);
        for l in &self.layers {
            let Some(own) = l.shading.filter(|_| l.meta.visible && l.meta.opacity > 0.) else {
                continue;
            };
            let is_whole = || l.mask.is_none() && l.live.is_none_or(LiveLayer::shows_everywhere);
            let sole = own.sole().filter(|_| is_whole());
            out = match (sole, out) {
                (Some(own), _) if l.meta.opacity == 1. => Some(own),
                (Some(own), Some(mut below)) => {
                    shading::over(&own, l.meta.opacity, &mut below);
                    Some(below)
                }
                _ => None,
            };
        }
        out
    }
    /// The planes that a layer shows as its colour.
    fn colors(&self, l: &Shown<'a>, active: Option<&'a [[f32; 4]]>) -> &'a [[f32; 4]] {
        let painted = active.filter(|_| self.is_active(l, UvPaintTarget::Color));
        painted.unwrap_or_else(|| l.pixels.get())
    }
    /// See [`UvLayersDocument::painted_texel`].
    pub fn painted_texel(
        &self,
        active: Option<&'a [[f32; 4]]>,
        before: Option<usize>,
    ) -> Option<usize> {
        let find = |layer: &Shown<'a>, texels: std::ops::Range<usize>| {
            if !layer.meta.visible || layer.meta.opacity == 0. {
                return None;
            }
            let cover = self.cover(layer, active);
            let pixels = self.colors(layer, active);
            let texels = texels.start..texels.end.min(pixels.len());
            let known = pixels.get(texels.clone()).unwrap_or_default();
            known
                .iter()
                .zip(texels)
                .find(|(p, i)| p[3] * cover.at(*i) * layer.meta.opacity > 0.)
                .map(|(_, i)| i)
        };
        let any = |texels: std::ops::Range<usize>| {
            let mut layers = self.layers.iter();
            layers.find_map(|layer| find(layer, texels.clone()))
        };
        before
            .and_then(|texel| any(texel..texel.saturating_add(1)))
            .or_else(|| any(0..usize::MAX))
    }
    /// Lay all layers over `output`, whose first texel is number `start`.
    pub fn composite_span(
        &self,
        active: Option<&'a [[f32; 4]]>,
        start: usize,
        output: &mut [[f32; 4]],
    ) {
        for l in &self.layers {
            if !l.meta.visible || l.meta.opacity == 0. {
                continue;
            }
            let cover = self.cover(l, active);
            let pixels = self.colors(l, active).iter().skip(start);
            for (offset, (dst, src)) in output.iter_mut().zip(pixels).enumerate() {
                // Retain the exact existing arithmetic for unmasked layers.
                let source = if cover.is_whole() {
                    *src
                } else {
                    let coverage = cover.at(start + offset);
                    src.map(|v| v * coverage)
                };
                *dst = uv_blend_over(source.map(|v| v * l.meta.opacity), *dst, l.meta.blend_mode);
            }
        }
    }
    /// Whether the layers have roughness or metalness, and height.
    pub fn surface(&self) -> [bool; 2] {
        let has = |f: fn(&Shown<'a>) -> bool| self.layers.iter().any(f);
        [has(|l| l.material.is_some()), has(|l| l.height.is_some())]
    }
}

#[derive(Clone, Debug)]
pub enum UvLayerOp {
    Create(String),
    Duplicate(u32),
    Delete(u32),
    Select(u32),
    Rename(u32, String),
    Reorder(u32, usize),
    Visible(u32, bool),
    Opacity(u32, f32),
    Lock(u32, bool),
    AlphaLock(u32, bool),
    /// Combine a layer with the one below it.
    MergeDown(u32),
    BlendMode(u32, UvBlendMode),
    AddMask(u32),
    /// Give a layer a finished mask, replacing any it has.
    SetMask(u32, Vec<f32>),
    RemoveMask(u32),
    MaskEnabled(u32, bool),
    PaintTarget(u32, UvPaintTarget),
    /// A new layer above the active one that fills itself.
    CreateLive(String, LiveLayer),
    /// Set what fills a layer. Changes with the same `run` belong to one drag and
    /// are undone together; 0 stands alone.
    SetLive {
        id: u32,
        live: LiveLayer,
        run: u64,
    },
    /// Turn a live layer into ordinary paint and an ordinary mask.
    Bake(u32),
}
#[derive(Clone)]
struct Layout {
    metas: Vec<UvLayerMeta>,
    active: u32,
    compositor: String,
}
impl Layout {
    fn bytes(&self) -> usize {
        self.metas.iter().map(|m| m.name.len() + 48).sum::<usize>() + 8 + self.compositor.len()
    }
}
#[derive(Default)]
struct PixelChange {
    id: u32,
    before: Option<Plane<[f32; 4]>>,
    after: Option<Plane<[f32; 4]>>,
    /// Absent if the layer keeps the mask, material or height it has.
    mask: Option<Swap<f32>>,
    material: Option<Swap<[f32; 4]>>,
    height: Option<Swap<f32>>,
    live_mask: Option<Swap<f32>>,
    /// What filled the layer before and after, if that changes.
    live: Option<[Option<LiveLayer>; 2]>,
    shading: Option<[Option<Shading>; 2]>,
}
/// A plane of a layer that comes, goes or is replaced as a whole.
struct Swap<T> {
    before: Option<Plane<T>>,
    after: Option<Plane<T>>,
}
/// Memory that an undo step needs for a plane. One that is the same everywhere takes
/// none.
fn kept<T: bytemuck::Pod + Send + Sync>(plane: &Option<Plane<T>>) -> usize {
    let plane = plane.as_ref().filter(|plane| plane.known_even().is_none());
    plane.map_or(0, |plane| plane.len() * size_of::<T>())
}
impl<T: bytemuck::Pod + Send + Sync> Swap<T> {
    fn side(&self, redo: bool) -> Option<Plane<T>> {
        if redo {
            self.after.clone()
        } else {
            self.before.clone()
        }
    }
    fn bytes(&self) -> usize {
        kept(&self.before) + kept(&self.after)
    }
}
impl PixelChange {
    /// A layer that is taken away.
    fn removed(layer: &UvLayerDocument) -> Self {
        Self {
            id: layer.meta.id,
            before: Some(layer.pixels.clone()),
            after: None,
            mask: Some(Swap {
                before: layer.mask.clone(),
                after: None,
            }),
            material: Some(Swap {
                before: layer.material.clone(),
                after: None,
            }),
            height: Some(Swap {
                before: layer.height.clone(),
                after: None,
            }),
            live_mask: Some(Swap {
                before: layer.live_mask.clone(),
                after: None,
            }),
            live: Some([layer.live.clone(), None]),
            shading: Some([layer.shading.clone(), None]),
        }
    }
    fn bytes(&self) -> usize {
        kept(&self.before)
            + kept(&self.after)
            + self.mask.as_ref().map_or(0, Swap::bytes)
            + self.material.as_ref().map_or(0, Swap::bytes)
            + self.height.as_ref().map_or(0, Swap::bytes)
            + self.live_mask.as_ref().map_or(0, Swap::bytes)
            + self
                .live
                .iter()
                .flatten()
                .flatten()
                .map(LiveLayer::bytes)
                .sum::<usize>()
            + self
                .shading
                .iter()
                .flatten()
                .flatten()
                .map(Shading::bytes)
                .sum::<usize>()
    }
}
/// The samples one stroke changed, as spans of the atlas in reading order.
struct Delta<T> {
    spans: Vec<(usize, usize)>,
    before: Vec<T>,
    after: Vec<T>,
}
impl<T: bytemuck::Pod> Delta<T> {
    /// Unchanged gaps up to this length are kept inside one span.
    const JOIN: usize = 4;

    fn between(before: &[T], after: &[T]) -> Self {
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for (i, (a, b)) in before.iter().zip(after).enumerate() {
            if bytemuck::bytes_of(a) == bytemuck::bytes_of(b) {
                continue;
            }
            match spans.last_mut() {
                Some((_, end)) if i - *end <= Self::JOIN => *end = i + 1,
                _ => spans.push((i, i + 1)),
            }
        }
        let gather = |from: &[T]| {
            let mut out = Vec::with_capacity(spans.iter().map(|(a, b)| b - a).sum());
            for &(start, end) in &spans {
                out.extend_from_slice(&from[start..end]);
            }
            out
        };
        Self {
            before: gather(before),
            after: gather(after),
            spans,
        }
    }
    /// Every sample of a plane worked out anew. A missing plane counts as clear.
    fn remade(stored: Option<&[T]>, count: usize, value: impl Fn(usize, T) -> T) -> Self {
        let clear;
        let before = match stored {
            Some(plane) => plane,
            None => {
                clear = vec![T::zeroed(); count];
                &clear
            }
        };
        let after: Vec<T> = before
            .iter()
            .enumerate()
            .map(|(i, v)| value(i, *v))
            .collect();
        Self::between(before, &after)
    }
    /// As `between`, looking only inside the given blocks. `value` gives the new
    /// sample from the one now stored, the texel's number, and its block and place
    /// there. A missing plane counts as clear.
    fn within(
        stored: Option<&[T]>,
        width: u32,
        blocks: &[ChangedBlock],
        value: impl Fn(T, usize, &ChangedBlock, usize) -> T,
    ) -> Self {
        let mut rows: Vec<(usize, usize, &ChangedBlock, usize)> = blocks
            .iter()
            .flat_map(|b| {
                (0..b.height).map(move |row| {
                    let start = ((b.y + row) * width + b.x) as usize;
                    (start, start + b.width as usize, b, (row * b.width) as usize)
                })
            })
            .collect();
        rows.sort_unstable_by_key(|row| row.0);
        let (mut spans, mut before, mut after) = (Vec::new(), Vec::new(), Vec::new());
        for (start, end, block, place) in rows {
            let mut span: Option<usize> = None;
            for i in start..end {
                let old = stored.map_or_else(T::zeroed, |s| s[i]);
                let new = value(old, i, block, place + i - start);
                if bytemuck::bytes_of(&old) == bytemuck::bytes_of(&new) {
                    if let Some(from) = span.take() {
                        spans.push((from, i));
                    }
                    continue;
                }
                span.get_or_insert(i);
                before.push(old);
                after.push(new);
            }
            if let Some(from) = span {
                spans.push((from, end));
            }
        }
        Self {
            spans,
            before,
            after,
        }
    }
    fn apply(&self, samples: &mut [T], redo: bool) {
        let mut source = if redo {
            &self.after[..]
        } else {
            &self.before[..]
        };
        for &(start, end) in &self.spans {
            let (now, rest) = source.split_at(end - start);
            samples[start..end].copy_from_slice(now);
            source = rest;
        }
    }
    fn bytes(&self) -> usize {
        std::mem::size_of_val(&self.spans[..])
            + std::mem::size_of_val(&self.before[..])
            + std::mem::size_of_val(&self.after[..])
    }
}
/// Paint added to one existing layer.
#[derive(Default)]
struct Stroke {
    layer: u32,
    color: Option<Delta<[f32; 4]>>,
    mask: Option<Delta<f32>>,
    material: Option<Delta<[f32; 4]>>,
    height: Option<Delta<f32>>,
    /// The layer had no material before.
    first_material: bool,
    /// The layer had no height before.
    first_height: bool,
    /// How far the layer's shading covers.
    shading: Option<Delta<f32>>,
    /// It covered the same everywhere before.
    even_shading: Option<f32>,
}
impl Stroke {
    fn color(layer: u32, delta: Delta<[f32; 4]>) -> Self {
        Self {
            layer,
            color: Some(delta),
            ..Self::default()
        }
    }
    fn mask(layer: u32, delta: Delta<f32>) -> Self {
        Self {
            layer,
            mask: Some(delta),
            ..Self::default()
        }
    }
    fn spans(&self) -> impl Iterator<Item = (usize, usize)> {
        let color = self.color.iter().flat_map(|d| &d.spans);
        let mask = self.mask.iter().flat_map(|d| &d.spans);
        let material = self.material.iter().flat_map(|d| &d.spans);
        let height = self.height.iter().flat_map(|d| &d.spans);
        let shading = self.shading.iter().flat_map(|d| &d.spans);
        let surface = material.chain(height).chain(shading);
        color.chain(mask).chain(surface).copied()
    }
    fn bytes(&self) -> usize {
        self.color.as_ref().map_or(0, Delta::bytes)
            + self.mask.as_ref().map_or(0, Delta::bytes)
            + self.material.as_ref().map_or(0, Delta::bytes)
            + self.height.as_ref().map_or(0, Delta::bytes)
            + self.shading.as_ref().map_or(0, Delta::bytes)
    }
    fn apply(&self, layer: &mut UvLayerDocument, redo: bool) {
        if let Some(delta) = &self.color {
            delta.apply(&mut layer.pixels, redo);
        }
        if let (Some(delta), Some(mask)) = (&self.mask, &mut layer.mask) {
            delta.apply(mask, redo);
        }
        if let Some(delta) = &self.material {
            if self.first_material && !redo {
                layer.material = None;
            } else {
                let count = layer.pixels.len();
                let plane = layer
                    .material
                    .get_or_insert_with(|| Plane::even([0.; 4], count));
                delta.apply(plane, redo);
            }
        }
        if let Some(delta) = &self.height {
            if self.first_height && !redo {
                layer.height = None;
            } else {
                let count = layer.pixels.len();
                let plane = layer.height.get_or_insert_with(|| Plane::even(0., count));
                delta.apply(plane, redo);
            }
        }
        if let (Some(delta), Some(shading)) = (&self.shading, &mut layer.shading) {
            match self.even_shading.filter(|_| !redo) {
                Some(before) => shading.coverage = Spread::Even(before),
                None => delta.apply(shading.coverage.plane_mut(layer.pixels.len()), redo),
            }
        }
    }
}
struct Change {
    before: Layout,
    after: Layout,
    pixels: Vec<PixelChange>,
    stroke: Option<Stroke>,
    /// The layer and run of a [`UvLayerOp::SetLive`] that may go on.
    run: Option<(u32, u64)>,
}
impl Change {
    fn bytes(&self) -> usize {
        self.before.bytes()
            + self.after.bytes()
            + self.pixels.iter().map(PixelChange::bytes).sum::<usize>()
            + self.stroke.as_ref().map_or(0, Stroke::bytes)
    }
}
/// Changes with everything a live layer may be made from, never to an old value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamps {
    /// The painted mask, and whether it is in use.
    pub mask: u64,
    /// Everything the layer shows.
    pub look: u64,
}
impl Stamps {
    /// A number no other call has given, in any set of layers.
    fn fresh() -> u64 {
        static LAST: AtomicU64 = AtomicU64::new(0);
        LAST.fetch_add(1, Ordering::Relaxed) + 1
    }
}
/// The height of one layer, away from it.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerHeight {
    id: u32,
    height: Option<Plane<f32>>,
    /// Whether the material of a live layer gives height, if that differs.
    lays: Option<bool>,
}
impl LayerHeight {
    pub fn bytes(&self) -> usize {
        self.height.as_ref().map_or(0, |plane| plane.len() * 4)
    }
}
pub struct UvLayers {
    document: Lent<UvLayersDocument>,
    /// Of layers changed since they were loaded, at `loaded`.
    stamps: HashMap<u32, Stamps>,
    loaded: u64,
    undo: VecDeque<Change>,
    redo: VecDeque<Change>,
    evicted: usize,
    limits: Limits,
    /// Texels changed by the last undo or redo, when it changed only those.
    exchanged: Option<Vec<(usize, usize)>>,
}
impl UvLayers {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        if !crate::valid_extent(width, height) {
            return Err("UV dimensions exceed texel indexing or address space".into());
        }
        check_room(width as usize * height as usize * COLOR)?;
        Self::restore(UvLayersDocument {
            width,
            height,
            seam_padding: 2.min(width).min(height),
            active_layer: 0,
            next_id: 1,
            compositor: UV_COMPOSITOR.into(),
            layers: vec![UvLayerDocument {
                meta: UvLayerMeta {
                    id: 0,
                    name: "Layer 1".into(),
                    visible: true,
                    opacity: 1.,
                    locked: false,
                    alpha_lock: false,
                    blend_mode: UvBlendMode::Normal,
                    mask_enabled: false,
                    paint_target: UvPaintTarget::Color,
                },
                pixels: Plane::even([0.; 4], width as usize * height as usize),
                mask: None,
                material: None,
                height: None,
                live: None,
                live_mask: None,
                shading: None,
            }],
        })
    }
    pub fn restore(mut document: UvLayersDocument) -> Result<Self, String> {
        document.validate()?;
        if document.has_recipes() {
            check_room(
                document
                    .value_count()
                    .saturating_sub(document.stored_count()),
            )?;
        }
        document.make_room();
        Ok(Self {
            document: Lent::new(document),
            stamps: HashMap::new(),
            loaded: Stamps::fresh(),
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            evicted: 0,
            limits: Limits::default(),
            exchanged: None,
        })
    }
    pub fn document(&self) -> &UvLayersDocument {
        &self.document
    }
    /// Keep only the small form of the numbers where [`UvLayersDocument::pack`] made it.
    /// This changes nothing that anybody can see.
    pub fn rest(&mut self) {
        if self.document.is_open() {
            self.document.quietly().rest();
        }
    }
    /// What a surface for brushes has to show in place of the active layer. `None` if it
    /// holds the very same numbers.
    pub fn at_work<'a>(&self, surface: &'a CpuSurface) -> Option<&'a [[f32; 4]]> {
        let active = self.active();
        let is_same = active.meta.paint_target == UvPaintTarget::Color
            && surface.plane().is_some_and(|p| p.shares(&active.pixels));
        (!is_same).then(|| surface.pixels())
    }
    /// Another pair of numbers after each change of the layers.
    pub fn changes(&self) -> [u64; 2] {
        [self.loaded, self.document.changes()]
    }
    /// The document for another thread, until its next change.
    pub fn lend(&self) -> Loan<UvLayersDocument> {
        self.document.lend()
    }
    pub fn active(&self) -> &UvLayerDocument {
        self.document
            .layers
            .iter()
            .find(|l| l.meta.id == self.document.active_layer)
            .unwrap()
    }
    /// Tells this set of layers from any that was here before or comes later.
    pub fn loaded(&self) -> u64 {
        self.loaded
    }
    /// See [`Stamps`].
    pub fn stamps(&self, id: u32) -> Stamps {
        let loaded = Stamps {
            mask: self.loaded,
            look: self.loaded,
        };
        self.stamps.get(&id).copied().unwrap_or(loaded)
    }
    fn touch(&mut self, id: u32, mask: bool) {
        let mut stamps = self.stamps(id);
        stamps.look = Stamps::fresh();
        if mask {
            stamps.mask = stamps.look;
        }
        self.stamps.insert(id, stamps);
    }
    /// Stamp every layer that a change makes look different.
    fn touch_changed(&mut self, change: &Change) {
        if let Some(stroke) = &change.stroke {
            self.touch(stroke.layer, stroke.mask.is_some());
        }
        for pixels in &change.pixels {
            self.touch(pixels.id, pixels.mask.is_some());
        }
        for meta in &change.after.metas {
            let old = change.before.metas.iter().find(|m| m.id == meta.id);
            if let Some(old) = old.filter(|old| *old != meta) {
                self.touch(meta.id, old.mask_enabled != meta.mask_enabled);
            }
        }
    }
    /// Resolve all live recipes on the processor, bottom to top. Rendering and
    /// export use this on a detached stack so cancellation discards the work.
    /// The same inputs and compositing rules drive the interactive evaluator.
    pub fn evaluate_live(
        &mut self,
        inputs: &crate::procedural::SurfaceInputs,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<(), String> {
        let (width, height) = inputs.texels().dimensions();
        if (width, height) != (self.document.width, self.document.height) {
            return Err("Recipe inputs must match the layer resolution".into());
        }
        for index in 0..self.document.layers.len() {
            let layer = &self.document.layers[index];
            let Some(live) = layer.live.as_ref() else {
                continue;
            };
            if cancel.load(Ordering::Relaxed) {
                return Err("Material evaluation cancelled".into());
            }
            let id = layer.meta.id;
            let program = live.program()?;
            let mask = layer
                .mask
                .as_ref()
                .filter(|_| layer.meta.mask_enabled && program.uses_painted_mask());
            let below = program
                .uses_color_below()
                .then(|| self.document.composite_below(id));
            let painted = crate::procedural::Painted {
                mask: mask.map(|m| &m[..]),
                below: below.as_deref(),
            };
            let planes = LivePlanes::evaluate(
                live,
                &program,
                inputs,
                painted,
                (0, 0, width, height),
                cancel,
            )
            .ok_or("Material evaluation was interrupted")?;
            if !self.lay(id, planes) {
                return Err(format!("Could not apply material to layer {id}"));
            }
        }
        Ok(())
    }

    /// Lay a finished result into the live layer it was worked out for. This is no
    /// edit: undo knows only the documents, from which the same follows again.
    /// Returns whether the result fits the layer as it is now.
    pub fn lay(&mut self, id: u32, planes: LivePlanes) -> bool {
        self.lay_from(id, planes, &Spare::default())
    }
    /// The same, with `spare` taking the planes that are replaced.
    pub fn lay_from(&mut self, id: u32, planes: LivePlanes, spare: &Spare) -> bool {
        let document = &mut *self.document;
        let (width, height) = (document.width, document.height);
        let count = width as usize * height as usize;
        let (x, y, w, h) = planes.region;
        let part = w as usize * h as usize;
        let layer = document.layers.iter_mut().find(|l| l.meta.id == id);
        let Some(layer) = layer.filter(|l| l.live.is_some()) else {
            return false;
        };
        let kept = planes.kept;
        let fits = x + w <= width
            && y + h <= height
            && (planes.mask.len() == part || kept.mask)
            && match layer.is_filled() {
                true => planes.pixels.is_some() || kept.color,
                false => planes.pixels.is_none(),
            }
            && planes.pixels.as_ref().is_none_or(|p| p.len() == part)
            && planes.material.as_ref().is_none_or(|p| p.len() == part)
            && planes.height.as_ref().is_none_or(|p| p.len() == part)
            && planes.shading.as_ref().is_none_or(|s| s.is_sized(part));
        if !fits {
            return false;
        }
        let whole = part == count;
        if layer.is_filled() {
            match planes.pixels {
                Some(pixels) if whole => {
                    let old = std::mem::replace(&mut layer.pixels, pixels.into());
                    old.into_spare()
                        .into_iter()
                        .for_each(|p| spare.keep_color(p));
                }
                Some(pixels) => lay_region(&mut layer.pixels, width, planes.region, &pixels),
                None => {}
            }
            if !kept.material {
                let old = lay_plane(
                    &mut layer.material,
                    planes.material,
                    width,
                    planes.region,
                    count,
                );
                spare.keep_color(old);
            }
            if !kept.height {
                let old = lay_plane(
                    &mut layer.height,
                    planes.height,
                    width,
                    planes.region,
                    count,
                );
                spare.keep_value(old);
            }
            if !kept.shading {
                match (planes.shading, &mut layer.shading) {
                    (Some(new), Some(shading)) if !whole => {
                        for (own, new) in shading.channels.iter_mut().zip(new.channels) {
                            match new {
                                Spread::Even(v) => *own = Spread::Even(v),
                                Spread::Texels(new) => {
                                    lay_region(own.plane_mut(count), width, planes.region, &new);
                                }
                            }
                        }
                    }
                    // Without a whole one before, a part of one says too little.
                    (Some(_), None) if !whole => {}
                    (new, own) => recycle_shading(std::mem::replace(own, new), spare),
                }
            }
        }
        if !kept.mask {
            let mask = Some(planes.mask);
            let old = lay_plane(&mut layer.live_mask, mask, width, planes.region, count);
            spare.keep_value(old);
        }
        self.touch(id, false);
        true
    }
    /// Take the height off every visible layer, for turning it into geometry. Colour,
    /// roughness, metalness and masks stay. The material of a live layer goes on
    /// working and gives no height any more. Hidden layers keep theirs: it was not part
    /// of what was shown.
    ///
    /// This is no step of the paint's own history, which ends here, because its steps
    /// know nothing of the height that is gone.
    pub fn take_height(&mut self) -> Vec<LayerHeight> {
        let mut taken: Vec<_> = self
            .document
            .layers
            .iter()
            .filter(|l| l.meta.visible)
            .map(|l| LayerHeight {
                id: l.meta.id,
                height: None,
                lays: l
                    .live
                    .as_ref()
                    .is_some_and(|l| l.laid().height)
                    .then_some(false),
            })
            .collect();
        self.exchange_height(&mut taken)
            .expect("nothing to give back");
        taken
    }
    /// Swap the height of layers with what is kept elsewhere. Layers that are gone stay
    /// out of it. An error if the layers have another size since.
    pub fn exchange_height(&mut self, heights: &mut [LayerHeight]) -> Result<(), String> {
        let texels = self.texels();
        let mut planes = heights.iter().filter_map(|kept| kept.height.as_ref());
        if planes.any(|plane| plane.len() != texels) {
            return Err("The size of its texture changed since.".into());
        }
        for kept in heights {
            let mut layers = self.document.layers.iter_mut();
            let Some(layer) = layers.find(|l| l.meta.id == kept.id) else {
                continue;
            };
            std::mem::swap(&mut layer.height, &mut kept.height);
            if let (Some(live), Some(lays)) = (&mut layer.live, &mut kept.lays) {
                let before = live.laid().height;
                live.set_lays_height(std::mem::replace(lays, before));
            }
            self.touch(kept.id, false);
        }
        self.clear_history();
        Ok(())
    }
    /// Bring paint along to some texels, each with the place where it lies now. All
    /// others keep theirs to the last bit. This ends the history of the paint, because
    /// its steps know only the places from before.
    pub fn move_texels(&mut self, moves: &[(u32, glam::Vec2)]) -> Result<(), String> {
        self.document.move_texels(moves)?;
        let ids: Vec<u32> = self.document.layers.iter().map(|l| l.meta.id).collect();
        for id in ids {
            self.touch(id, true);
        }
        self.clear_history();
        Ok(())
    }
    pub fn paintable(&self) -> Result<(), String> {
        if self.active().is_filled() && self.active().meta.paint_target == UvPaintTarget::Color {
            Err("A material fills this layer. Paint its mask, or bake it to paint on it.".into())
        } else if self.active().meta.locked {
            Err("The active UV layer is locked against painting".into())
        } else if !self.active().meta.visible {
            Err("Show the active UV layer before painting".into())
        } else {
            Ok(())
        }
    }
    fn layout(&self) -> Layout {
        Layout {
            metas: self
                .document
                .layers
                .iter()
                .map(|l| l.meta.clone())
                .collect(),
            active: self.document.active_layer,
            compositor: self.document.compositor.clone(),
        }
    }
    pub fn history_bytes(&self) -> usize {
        self.undo.iter().chain(&self.redo).map(Change::bytes).sum()
    }
    pub fn undo_count(&self) -> usize {
        self.undo.len()
    }
    pub fn redo_count(&self) -> usize {
        self.redo.len()
    }
    pub fn evicted(&self) -> usize {
        self.evicted
    }
    pub fn evict_oldest(&mut self) -> bool {
        if self.undo.pop_front().is_some() || self.redo.pop_front().is_some() {
            self.evicted += 1;
            true
        } else {
            false
        }
    }
    /// Retain the high-water mark across resolution changes of the same
    /// object. Issued identifiers stay reserved even when a redo is discarded.
    pub fn reserve_ids(&mut self, other: &Self) {
        self.document.next_id = self.document.next_id.max(other.document.next_id);
    }
    pub fn clear_redo(&mut self) {
        self.redo.clear();
    }
    pub fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
    fn record(&mut self, change: Change) -> Result<(), String> {
        let bytes = change.bytes();
        self.limits.check_step(bytes)?;
        self.redo.clear();
        while self.history_bytes() > self.limits.history.saturating_sub(bytes)
            || self.undo.len() >= UV_HISTORY_ENTRIES
        {
            if self.undo.pop_front().is_none() {
                break;
            }
            self.evicted += 1;
        }
        self.undo.push_back(change);
        Ok(())
    }
    fn apply_change(&mut self, change: &Change, redo: bool) {
        let layout = if redo { &change.after } else { &change.before };
        self.apply_layout(layout, &change.pixels, redo);
        let Some(stroke) = &change.stroke else {
            return;
        };
        let mut layers = self.document.layers.iter_mut();
        if let Some(layer) = layers.find(|l| l.meta.id == stroke.layer) {
            stroke.apply(layer, redo);
        }
    }
    fn apply_layout(&mut self, layout: &Layout, pixels: &[PixelChange], redo: bool) {
        let mut old = std::mem::take(&mut self.document.layers);
        self.document.layers = layout
            .metas
            .iter()
            .map(|m| {
                let change = pixels.iter().find(|p| p.id == m.id);
                let replacement = change.and_then(|p| {
                    if redo {
                        p.after.as_ref()
                    } else {
                        p.before.as_ref()
                    }
                });
                let mut old_layer = old
                    .iter()
                    .position(|l| l.meta.id == m.id)
                    .map(|i| old.swap_remove(i));
                let mask = match change.and_then(|p| p.mask.as_ref()) {
                    Some(change) => change.side(redo),
                    None => old_layer.as_mut().and_then(|l| l.mask.take()),
                };
                let material = match change.and_then(|p| p.material.as_ref()) {
                    Some(change) => change.side(redo),
                    None => old_layer.as_mut().and_then(|l| l.material.take()),
                };
                let height = match change.and_then(|p| p.height.as_ref()) {
                    Some(change) => change.side(redo),
                    None => old_layer.as_mut().and_then(|l| l.height.take()),
                };
                let live_mask = match change.and_then(|p| p.live_mask.as_ref()) {
                    Some(change) => change.side(redo),
                    None => old_layer.as_mut().and_then(|l| l.live_mask.take()),
                };
                let live = match change.and_then(|p| p.live.as_ref()) {
                    Some(sides) => sides[usize::from(redo)].clone(),
                    None => old_layer.as_mut().and_then(|l| l.live.take()),
                };
                let shading = match change.and_then(|p| p.shading.as_ref()) {
                    Some(sides) => sides[usize::from(redo)].clone(),
                    None => old_layer.as_mut().and_then(|l| l.shading.take()),
                };
                let data = match replacement {
                    Some(pixels) => pixels.clone(),
                    None => old_layer.unwrap().pixels,
                };
                UvLayerDocument {
                    meta: m.clone(),
                    pixels: data,
                    mask,
                    material,
                    height,
                    live,
                    live_mask,
                    shading,
                }
            })
            .collect();
        self.document.active_layer = layout.active;
        self.document.compositor = layout.compositor.clone();
        // next_id is an allocation high-water mark; Undo never reuses identities.
    }
    pub fn edit(&mut self, op: UvLayerOp) -> Result<bool, String> {
        if let UvLayerOp::PaintTarget(id, target) = op {
            let l = self
                .document
                .layers
                .iter_mut()
                .find(|l| l.meta.id == id)
                .ok_or("Unknown UV layer")?;
            if target == UvPaintTarget::Mask && (!l.meta.mask_enabled || l.mask.is_none()) {
                return Err("Add and enable the layer mask before selecting Mask".into());
            }
            let changed = l.meta.paint_target != target;
            l.meta.paint_target = target;
            return Ok(changed);
        }
        if let UvLayerOp::Select(id) = op {
            if !self.document.layers.iter().any(|l| l.meta.id == id) {
                return Err("Unknown UV layer".into());
            }
            let changed = self.document.active_layer != id;
            self.document.active_layer = id;
            return Ok(changed);
        }
        if let Some(changed) = self.go_on(&op)? {
            return Ok(changed);
        }
        let before = self.layout();
        let mut after = before.clone();
        let mut pixels = Vec::new();
        let mut allocated = None;
        let mut run = None;
        let find = |id: u32, metas: &Vec<UvLayerMeta>| {
            metas
                .iter()
                .position(|m| m.id == id)
                .ok_or_else(|| "Unknown UV layer".to_string())
        };
        let (op, filled) = match op {
            UvLayerOp::CreateLive(name, live) => (UvLayerOp::Create(name), Some(live)),
            op => (op, None),
        };
        match op {
            UvLayerOp::Create(name) => {
                let id = self.document.next_id;
                if let Some(live) = &filled {
                    live.check()?;
                }
                check_identity(id)?;
                // Room for everything that the material is going to lay.
                let channels = filled.as_ref().map_or(COLOR, |live| {
                    let mask = 1;
                    COLOR + mask + live.laid().channels()
                });
                self.check_more(channels)?;
                let name = if name.is_empty() {
                    format!("UV Layer {}", id + 1)
                } else {
                    name
                };
                if name.len() > 256 {
                    return Err("UV layer name is too long".into());
                }
                let index = find(after.active, &after.metas)? + 1;
                after.metas.insert(
                    index,
                    UvLayerMeta {
                        id,
                        name,
                        visible: true,
                        opacity: 1.,
                        locked: false,
                        alpha_lock: false,
                        blend_mode: UvBlendMode::Normal,
                        mask_enabled: false,
                        paint_target: UvPaintTarget::Color,
                    },
                );
                after.active = id;
                allocated = Some(id);
                pixels.push(PixelChange {
                    id,
                    after: Some(Plane::even([0.; 4], self.texels())),
                    live: filled.map(|live| [None, Some(live)]),
                    ..Default::default()
                });
            }
            UvLayerOp::SetLive { id, live, run: r } => {
                let i = find(id, &after.metas)?;
                self.admits_live(id, &live)?;
                let layer = &self.document.layers[i];
                let live = Some(live).filter(|l| !l.is_empty());
                if layer.live == live {
                    return Ok(false);
                }
                // A live mask that comes or goes takes its plane along.
                let plane = (layer.live.is_none() || live.is_none()).then(|| Swap {
                    before: layer.live_mask.clone(),
                    after: None,
                });
                pixels.push(PixelChange {
                    id,
                    live_mask: plane,
                    live: Some([layer.live.clone(), live]),
                    ..Default::default()
                });
                run = (r != 0).then_some((id, r));
            }
            UvLayerOp::Bake(id) => {
                let i = find(id, &after.metas)?;
                let layer = &self.document.layers[i];
                if layer.live.is_none() {
                    return Ok(false);
                }
                if layer.meta.locked {
                    return Err("This layer is locked".into());
                }
                if layer.live_mask.is_none() {
                    return Err("This layer is still being worked out".into());
                }
                let cover = layer.cover();
                let mask: Vec<f32> = (0..layer.pixels.len()).map(|i| cover.at(i)).collect();
                // A material that shows everywhere leaves no mask behind.
                let mask = Some(mask).filter(|m| layer.mask.is_some() || m.iter().any(|v| *v < 1.));
                let mask = mask.map(Plane::from);
                if mask.is_some() {
                    after.metas[i].mask_enabled = true;
                }
                pixels.push(PixelChange {
                    id,
                    mask: Some(Swap {
                        before: layer.mask.clone(),
                        after: mask,
                    }),
                    live_mask: Some(Swap {
                        before: layer.live_mask.clone(),
                        after: None,
                    }),
                    live: Some([layer.live.clone(), None]),
                    ..Default::default()
                });
            }
            UvLayerOp::CreateLive(..) => unreachable!("taken apart above"),
            UvLayerOp::Duplicate(source) => {
                let index = find(source, &after.metas)?;
                let id = self.document.next_id;
                check_identity(id)?;
                self.check_more(self.document.layers[index].channels())?;
                self.limits.check_step(
                    self.document.layers[index].bytes()
                        + before.bytes()
                        + after.bytes()
                        + 48
                        + self.document.layers[index].meta.name.len()
                        + 5,
                )?;
                let mut meta = after.metas[index].clone();
                meta.id = id;
                meta.name = format!("{} copy", meta.name);
                if meta.name.len() > 256 {
                    return Err("Duplicate layer name exceeds its limit; shorten it first".into());
                }
                after.metas.insert(index + 1, meta);
                after.active = id;
                allocated = Some(id);
                pixels.push(PixelChange {
                    id,
                    before: None,
                    after: Some(self.document.layers[index].pixels.clone()),
                    mask: Some(Swap {
                        before: None,
                        after: self.document.layers[index].mask.clone(),
                    }),
                    material: Some(Swap {
                        before: None,
                        after: self.document.layers[index].material.clone(),
                    }),
                    height: Some(Swap {
                        before: None,
                        after: self.document.layers[index].height.clone(),
                    }),
                    live_mask: Some(Swap {
                        before: None,
                        after: self.document.layers[index].live_mask.clone(),
                    }),
                    live: Some([None, self.document.layers[index].live.clone()]),
                    shading: Some([None, self.document.layers[index].shading.clone()]),
                });
            }
            UvLayerOp::Delete(id) => {
                let index = find(id, &after.metas)?;
                if after.metas.len() == 1 {
                    return Err("Keep at least one UV layer".into());
                }
                self.limits.check_step(
                    self.document.layers[index].bytes() + before.bytes() + after.bytes(),
                )?;
                after.metas.remove(index);
                if after.active == id {
                    after.active = after.metas[index.min(after.metas.len() - 1)].id;
                }
                pixels.push(PixelChange::removed(&self.document.layers[index]));
            }
            UvLayerOp::Select(id) => {
                find(id, &after.metas)?;
                after.active = id;
            }
            UvLayerOp::Rename(id, name) => {
                if name.is_empty() || name.len() > 256 {
                    return Err("Use a nonempty UV layer name up to 256 bytes".into());
                }
                let i = find(id, &after.metas)?;
                after.metas[i].name = name;
            }
            UvLayerOp::Reorder(id, index) => {
                if index >= after.metas.len() {
                    return Err("Invalid UV layer order".into());
                }
                let i = find(id, &after.metas)?;
                let m = after.metas.remove(i);
                after.metas.insert(index, m);
            }
            UvLayerOp::Visible(id, value) => {
                let i = find(id, &after.metas)?;
                after.metas[i].visible = value;
            }
            UvLayerOp::Opacity(id, value) => {
                if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                    return Err("UV layer opacity must be finite in [0,1]".into());
                }
                let i = find(id, &after.metas)?;
                after.metas[i].opacity = value;
            }
            UvLayerOp::Lock(id, value) => {
                let i = find(id, &after.metas)?;
                after.metas[i].locked = value;
            }
            UvLayerOp::AlphaLock(id, value) => {
                let i = find(id, &after.metas)?;
                after.metas[i].alpha_lock = value;
            }
            UvLayerOp::MergeDown(id) => {
                let i = find(id, &after.metas)?;
                if i == 0 {
                    return Err("There is no layer below to merge into".into());
                }
                let (lower, upper) = (&self.document.layers[i - 1], &self.document.layers[i]);
                if lower.meta.locked || upper.meta.locked {
                    return Err("Unlock both layers before merging them".into());
                }
                let merged = self.document.next_id;
                check_identity(merged)?;
                let mut meta = lower.meta.clone();
                meta.id = merged;
                meta.opacity = 1.;
                meta.visible = lower.meta.visible || upper.meta.visible;
                meta.mask_enabled = false;
                meta.paint_target = UvPaintTarget::Color;
                // The lower layer's own blend stays with the merged layer.
                // Both old layers remain in the undo entry.
                check_room(lower.values().saturating_add(upper.values()))?;
                let mut output = vec![[0.; 4]; lower.pixels.len()];
                composite_layer(lower, UvBlendMode::Normal, &mut output);
                composite_layer(upper, upper.meta.blend_mode, &mut output);
                let has_material = lower.material.is_some() || upper.material.is_some();
                let material = has_material.then(|| {
                    let mut output = vec![[0.; 4]; lower.pixels.len()];
                    for layer in [lower, upper] {
                        let Some(plane) = layer.material.as_ref().filter(|_| layer.meta.visible)
                        else {
                            continue;
                        };
                        let cover = layer.cover();
                        for (i, (dst, src)) in output.iter_mut().zip(&**plane).enumerate() {
                            let scale = cover.at(i) * layer.meta.opacity;
                            *dst = material::over(*src, scale, *dst);
                        }
                    }
                    output
                });
                let has_height = lower.height.is_some() || upper.height.is_some();
                let height = has_height.then(|| {
                    let mut output = vec![0.; lower.pixels.len()];
                    for layer in [lower, upper].into_iter().filter(|l| l.meta.visible) {
                        let Some(plane) = &layer.height else {
                            continue;
                        };
                        let cover = layer.cover();
                        for (i, (dst, src)) in output.iter_mut().zip(&**plane).enumerate() {
                            let sum = *dst + src * cover.at(i) * layer.meta.opacity;
                            *dst = relief::valid_height(sum);
                        }
                    }
                    output
                });
                let covers = [upper, lower].map(|layer| {
                    let (cover, opacity) = (layer.cover(), layer.meta.opacity);
                    move |i: usize| cover.at(i) * opacity
                });
                let [above, below] = &covers;
                let count = lower.pixels.len();
                let shading = shading::merged(
                    upper
                        .visible_shading()
                        .map(|s| (s, above as shading::Cover)),
                    lower
                        .visible_shading()
                        .map(|s| (s, below as shading::Cover)),
                    count,
                );
                let channels = COLOR
                    + MATERIAL * usize::from(has_material)
                    + usize::from(has_height)
                    + shading.as_ref().map_or(0, Shading::planes);
                let others = self.document.value_count() - lower.values() - upper.values();
                let own = count.saturating_mul(channels);
                self.limits.check_room(others.saturating_add(own))?;
                for removed in [lower, upper] {
                    pixels.push(PixelChange::removed(removed));
                }
                pixels.push(PixelChange {
                    id: merged,
                    after: Some(output.into()),
                    material: material.map(|after| Swap {
                        before: None,
                        after: Some(after.into()),
                    }),
                    height: height.map(|after| Swap {
                        before: None,
                        after: Some(after.into()),
                    }),
                    shading: shading.map(|after| [None, Some(after)]),
                    ..Default::default()
                });
                after.metas.remove(i);
                after.metas[i - 1] = meta;
                after.active = merged;
                allocated = Some(merged);
            }
            UvLayerOp::BlendMode(id, mode) => {
                let i = find(id, &after.metas)?;
                after.metas[i].blend_mode = mode;
            }
            UvLayerOp::AddMask(id) => {
                let i = find(id, &after.metas)?;
                if self.document.layers[i].mask.is_some() {
                    return Ok(false);
                }
                let count = self.document.layers[i].pixels.len();
                self.check_more(1)?;
                self.limits
                    .check_step(count * 4 + before.bytes() + after.bytes())?;
                after.metas[i].mask_enabled = true;
                if self.document.layers[i].is_filled() {
                    // There is nothing else to paint on this layer.
                    after.metas[i].paint_target = UvPaintTarget::Mask;
                }
                pixels.push(PixelChange {
                    id,
                    mask: Some(Swap {
                        before: None,
                        after: Some(Plane::even(1., count)),
                    }),
                    ..Default::default()
                });
            }
            UvLayerOp::SetMask(id, mask) => {
                let i = find(id, &after.metas)?;
                let layer = &self.document.layers[i];
                if layer.meta.locked {
                    return Err("This layer is locked".into());
                }
                let count = layer.pixels.len();
                if mask.len() != count
                    || mask
                        .iter()
                        .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
                {
                    return Err("Invalid layer mask".into());
                }
                if layer.mask.is_none() {
                    self.check_more(1)?;
                }
                after.metas[i].mask_enabled = true;
                pixels.push(PixelChange {
                    id,
                    mask: Some(Swap {
                        before: layer.mask.clone(),
                        after: Some(mask.into()),
                    }),
                    ..Default::default()
                });
            }
            UvLayerOp::RemoveMask(id) => {
                let i = find(id, &after.metas)?;
                let Some(mask) = self.document.layers[i].mask.as_ref() else {
                    return Ok(false);
                };
                self.limits
                    .check_step(mask.len() * 4 + before.bytes() + after.bytes())?;
                after.metas[i].mask_enabled = false;
                after.metas[i].paint_target = UvPaintTarget::Color;
                pixels.push(PixelChange {
                    id,
                    mask: Some(Swap {
                        before: Some(mask.clone()),
                        after: None,
                    }),
                    ..Default::default()
                });
            }
            UvLayerOp::MaskEnabled(id, enabled) => {
                let i = find(id, &after.metas)?;
                if self.document.layers[i].mask.is_none() {
                    return Err("Add a layer mask first".into());
                }
                after.metas[i].mask_enabled = enabled;
                if !enabled {
                    after.metas[i].paint_target = UvPaintTarget::Color;
                }
            }
            UvLayerOp::PaintTarget(_, _) => unreachable!(),
        }
        if before.metas == after.metas && before.active == after.active && pixels.is_empty() {
            return Ok(false);
        }
        let has_mask = self.document.layers.iter().any(|l| {
            after.metas.iter().any(|m| m.id == l.meta.id)
                && pixels
                    .iter()
                    .find(|p| p.id == l.meta.id)
                    .and_then(|p| p.mask.as_ref())
                    .map_or(l.mask.is_some(), |m| m.after.is_some())
        }) || pixels
            .iter()
            .any(|p| p.mask.as_ref().is_some_and(|m| m.after.is_some()));
        // Work on whole layers never takes a layer's material or height alone.
        let has_surface = pixels.iter().any(|p| {
            p.material.as_ref().is_some_and(|m| m.after.is_some())
                || p.height.as_ref().is_some_and(|h| h.after.is_some())
                || p.live.as_ref().is_some_and(|[_, after]| after.is_some())
                || p.shading.as_ref().is_some_and(|[_, after]| after.is_some())
        }) || self.document.layers.iter().any(|l| {
            let change = pixels.iter().find(|p| p.id == l.meta.id);
            let live = change.is_none_or(|p| p.live.is_none()) && l.live.is_some();
            after.metas.iter().any(|m| m.id == l.meta.id)
                && (l.material.is_some() || l.height.is_some() || l.shading.is_some() || live)
        });
        after.compositor = compositor_for(
            after.metas.iter().map(|m| m.blend_mode),
            has_mask,
            has_surface,
        )
        .into();
        let change = Change {
            before,
            after,
            pixels,
            stroke: None,
            run,
        };
        self.limits.check_step(change.bytes())?;
        self.apply_layout(&change.after, &change.pixels, true);
        self.touch_changed(&change);
        if let Some(id) = allocated {
            self.document.next_id = id + 1;
        }
        self.record(change)?;
        Ok(true)
    }
    fn texels(&self) -> usize {
        self.document.width as usize * self.document.height as usize
    }
    /// Refuse more planes than there is room for, with so many numbers for each texel.
    fn check_more(&self, channels: usize) -> Result<(), String> {
        let more = self.texels().saturating_mul(channels);
        self.limits
            .check_room(self.document.value_count().saturating_add(more))?;
        check_room(more)
    }
    /// Whether a layer can be filled by `live`.
    fn admits_live(&self, id: u32, live: &LiveLayer) -> Result<(), String> {
        let layer = self.document.layers.iter().find(|l| l.meta.id == id);
        let layer = layer.ok_or("Unknown UV layer")?;
        if layer.meta.locked {
            return Err("This layer is locked".into());
        }
        live.check()?;
        if live.graph.is_some() != layer.is_filled() {
            return Err(
                "Add a material as a layer of its own, or bake the one that is there".into(),
            );
        }
        let count = layer.pixels.len();
        let others = self.document.value_count() - layer.values();
        let own = count.saturating_mul(layer.channels_with(live));
        self.limits.check_room(others.saturating_add(own))?;
        check_room(own)
    }
    /// Take the next step of a drag into the last undo step, if `op` is one.
    fn go_on(&mut self, op: &UvLayerOp) -> Result<Option<bool>, String> {
        let UvLayerOp::SetLive { id, live, run } = op else {
            return Ok(None);
        };
        let same_run = self.undo.back().is_some_and(|c| c.run == Some((*id, *run)));
        if !same_run || !self.redo.is_empty() || live.is_empty() {
            return Ok(None);
        }
        self.admits_live(*id, live)?;
        let mut layers = self.document.layers.iter_mut();
        let Some(layer) = layers.find(|l| l.meta.id == *id && l.live.is_some()) else {
            return Ok(None);
        };
        if layer.live.as_ref() == Some(live) {
            return Ok(Some(false));
        }
        layer.live = Some(live.clone());
        let change = self.undo.back_mut().expect("checked above");
        if let Some([_, after]) = change.pixels.first_mut().and_then(|p| p.live.as_mut()) {
            *after = Some(live.clone());
        }
        self.touch(*id, false);
        Ok(Some(true))
    }
    /// A complete accepted stroke/project commit to the current selected source.
    pub fn paint(&mut self, id: u32, after: Vec<[f32; 4]>) -> Result<bool, String> {
        self.paint_on(id, self.active().meta.paint_target, after)
    }
    pub fn paint_on(
        &mut self,
        id: u32,
        target: UvPaintTarget,
        after: Vec<[f32; 4]>,
    ) -> Result<bool, String> {
        self.paintable()?;
        if id != self.document.active_layer || target != self.active().meta.paint_target {
            return Err("The UV paint target changed during the transaction".into());
        }
        if target == UvPaintTarget::Mask {
            return self.paint_mask_workspace(id, after);
        }
        let before = &self.active().pixels;
        if !valid_uv_pixels(&after, before.len()) {
            return Err("Invalid UV paint result".into());
        }
        if same_uv_pixels(before, &after) {
            return Ok(false);
        }
        check_room(before.len().saturating_mul(8))?;
        let stroke = Stroke::color(id, Delta::between(before, &after));
        self.commit_stroke(stroke)
    }
    /// Whether the active layer can take a stroke of this style, which may need
    /// room for its first material.
    pub fn admits(&self, style: &StrokeStyle) -> Result<(), String> {
        let layer = self.active();
        let material = layer.material.is_none() && style.changes_material(false);
        let height = layer.height.is_none() && style.changes_height(false);
        let shading = layer.even_shading_under(style).is_some();
        if layer.meta.paint_target != UvPaintTarget::Color {
            return Ok(());
        }
        if shading {
            return self.check_more(1);
        }
        let more = MATERIAL * usize::from(material) + usize::from(height);
        if more > 0 {
            return self.check_more(more).map_err(|_| {
                "This object's layers leave no room for roughness, metal or height. \
                    Merge layers or choose a smaller texture size."
                    .into()
            });
        }
        Ok(())
    }
    /// Commit a stroke that touched only `blocks` of the working surface. Cost
    /// follows the painted area, not the size of the atlas.
    pub fn paint_blocks(
        &mut self,
        id: u32,
        target: UvPaintTarget,
        work: &[[f32; 4]],
        blocks: &[ChangedBlock],
        style: &StrokeStyle,
    ) -> Result<bool, String> {
        self.paintable()?;
        self.admits(style)?;
        if id != self.document.active_layer || target != self.active().meta.paint_target {
            return Err("The UV paint target changed during the transaction".into());
        }
        let width = self.document.width;
        let active = self.active();
        if work.len() != active.pixels.len() {
            return Err("Invalid UV paint result".into());
        }
        let valid = blocks.iter().all(|b| {
            (b.y..b.y + b.height).all(|y| {
                let start = (y * width + b.x) as usize;
                let row = &work[start..start + b.width as usize];
                valid_uv_pixels(row, row.len())
            })
        });
        if !valid {
            return Err("Invalid UV paint result".into());
        }
        let stroke = match target {
            UvPaintTarget::Color => {
                let mut stroke = Stroke::color(
                    id,
                    Delta::within(Some(&active.pixels), width, blocks, |_, i, _, _| work[i]),
                );
                let plane = active.material.as_deref();
                if style.changes_material(plane.is_some()) {
                    stroke.first_material = plane.is_none();
                    stroke.material = Some(Delta::within(
                        plane,
                        width,
                        blocks,
                        |m, i, block, at| match block.coverage.get(at) {
                            Some(&coverage) if coverage > 0. => {
                                style.material_after(m, coverage, active.pixels[i][3])
                            }
                            _ => m,
                        },
                    ));
                }
                let plane = active.height.as_deref();
                if style.changes_height(plane.is_some()) {
                    stroke.first_height = plane.is_none();
                    stroke.height = Some(Delta::within(plane, width, blocks, |h, i, block, at| {
                        if !style.lays_height() {
                            return block.relief.get(at).copied().unwrap_or(h);
                        }
                        match block.coverage.get(at) {
                            Some(&coverage) if coverage > 0. => {
                                style.height_after(h, coverage, active.pixels[i][3])
                            }
                            _ => h,
                        }
                    }));
                }
                if style.changes_shading(active.shading.is_some()) {
                    stroke.even_shading = active.even_shading_under(style);
                    let even = stroke.even_shading;
                    let plane = active.shading.as_ref().map(|s| &s.coverage);
                    let whole;
                    let plane = match plane {
                        Some(Spread::Texels(plane)) => &plane[..],
                        _ => {
                            whole = vec![even.unwrap_or(1.); active.pixels.len()];
                            &whole
                        }
                    };
                    let left = |v: f32, _: usize, block: &ChangedBlock, at: usize| {
                        let coverage = block.coverage.get(at).copied().unwrap_or(0.);
                        v * (1. - coverage).clamp(0., 1.)
                    };
                    stroke.shading = Some(Delta::within(Some(plane), width, blocks, left));
                }
                stroke
            }
            UvPaintTarget::Mask => {
                let mask = active.mask.as_ref().ok_or("Missing active mask")?;
                let delta = Delta::within(Some(mask), width, blocks, |m, i, _, _| {
                    let p = work[i];
                    if same_uv_pixels(&[[m, m, m, 1.]], &[p]) {
                        m
                    } else {
                        uv_mask_coverage(p)
                    }
                });
                Stroke::mask(id, delta)
            }
        };
        if stroke.spans().next().is_none() {
            return Ok(false);
        }
        self.commit_stroke(stroke)
    }
    /// Rework the working pixels of the active layer, or its mask when that is
    /// what is being painted, as one undoable step.
    pub fn edit_pixels(
        &mut self,
        change: impl FnOnce(&mut [[f32; 4]], u32, u32),
    ) -> Result<bool, String> {
        self.paintable()?;
        let (id, target) = (self.document.active_layer, self.active().meta.paint_target);
        check_room(self.texels().saturating_mul(2 * COLOR))?;
        let before = self.active().working_pixels();
        let mut work = before.clone();
        change(&mut work, self.document.width, self.document.height);
        let locked = self.active().meta.alpha_lock && target == UvPaintTarget::Color;
        crate::pixel_filter::keep_valid(&mut work, locked.then_some(&before[..]));
        if target == UvPaintTarget::Mask {
            for p in &mut work {
                let gray = uv_mask_coverage([uv_luminance(*p), 0., 0., p[3]]);
                *p = [gray, gray, gray, 1.];
            }
        }
        self.paint_on(id, target, work)
    }
    /// Lay one style over the active layer, as far as `coverage` says for each
    /// texel, as one undoable step. `change` does the same to its colour.
    pub fn fill(
        &mut self,
        style: &StrokeStyle,
        coverage: impl Fn(usize) -> f32,
        change: impl FnOnce(&mut [[f32; 4]], u32, u32),
    ) -> Result<bool, String> {
        self.paintable()?;
        self.admits(style)?;
        let layer = self.active();
        let changes_material = style.changes_material(layer.material.is_some());
        let changes_height = style.changes_height(layer.height.is_some());
        let changes_shading = style.changes_shading(layer.shading.is_some());
        if layer.meta.paint_target == UvPaintTarget::Mask
            || !(changes_material || changes_height || changes_shading)
        {
            return self.edit_pixels(change);
        }
        let covered = |i: usize| (coverage(i).clamp(0., 1.), layer.pixels[i][3]);
        let mut stroke = Stroke {
            layer: layer.meta.id,
            first_material: changes_material && layer.material.is_none(),
            first_height: changes_height && layer.height.is_none(),
            ..Default::default()
        };
        if changes_material {
            stroke.material = Some(Delta::remade(
                layer.material.as_deref(),
                layer.pixels.len(),
                |i, m| {
                    let (coverage, paint) = covered(i);
                    style.material_after(m, coverage, paint)
                },
            ));
        }
        if changes_height {
            stroke.height = Some(Delta::remade(
                layer.height.as_deref(),
                layer.pixels.len(),
                |i, h| {
                    let (coverage, paint) = covered(i);
                    style.height_after(h, coverage, paint)
                },
            ));
        }
        if let Some(shading) = layer.shading.as_ref().filter(|_| changes_shading) {
            let (count, own) = (layer.pixels.len(), &shading.coverage);
            let before = crate::threads::each(count, |i| own.at(i as usize));
            stroke.even_shading = own.even();
            stroke.shading = Some(Delta::remade(Some(&before), count, |i, v| {
                v * (1. - covered(i).0)
            }));
        }
        if style.color {
            let mut work = layer.pixels.to_vec();
            change(&mut work, self.document.width, self.document.height);
            let locked = layer.meta.alpha_lock.then_some(&layer.pixels[..]);
            crate::pixel_filter::keep_valid(&mut work, locked);
            stroke.color = Some(Delta::between(&layer.pixels, &work));
        }
        if stroke.spans().next().is_none() {
            return Ok(false);
        }
        self.commit_stroke(stroke)
    }
    /// Replace the height of the active layer with a reworked copy, as one
    /// undoable step. The copy starts flat if the layer has no height yet.
    pub fn edit_height(
        &mut self,
        change: impl FnOnce(&mut [f32], &UvLayerDocument),
    ) -> Result<bool, String> {
        self.paintable()?;
        let any = HeightPaint {
            height: 0.,
            level: false,
        };
        self.admits(&StrokeStyle {
            height: Some(any),
            ..Default::default()
        })?;
        let layer = self.active();
        let flat = || Plane::even(0., layer.pixels.len());
        let before = layer.height.clone().unwrap_or_else(flat);
        let mut after = before.to_vec();
        change(&mut after, layer);
        for h in &mut after {
            *h = relief::valid_height(*h);
        }
        let stroke = Stroke {
            layer: layer.meta.id,
            height: Some(Delta::between(&before, &after)),
            first_height: layer.height.is_none(),
            ..Default::default()
        };
        if stroke.spans().next().is_none() {
            return Ok(false);
        }
        self.commit_stroke(stroke)
    }
    fn commit_stroke(&mut self, stroke: Stroke) -> Result<bool, String> {
        let before = self.layout();
        let mut after = before.clone();
        if stroke.first_material || stroke.first_height {
            after.compositor = UV_FULL_COMPOSITOR.into();
        }
        let change = Change {
            before,
            after,
            pixels: Vec::new(),
            stroke: Some(stroke),
            run: None,
        };
        self.limits.check_step(change.bytes())?;
        self.apply_change(&change, true);
        self.touch_changed(&change);
        self.record(change)?;
        Ok(true)
    }
    fn paint_mask_workspace(&mut self, id: u32, after: Vec<[f32; 4]>) -> Result<bool, String> {
        let before = self.active().mask.as_ref().ok_or("Missing active mask")?;
        if !self.active().meta.mask_enabled
            || !valid_uv_pixels(&after, before.len())
            || after
                .iter()
                .any(|p| p[0].to_bits() != p[1].to_bits() || p[0].to_bits() != p[2].to_bits())
        {
            return Err("Invalid grayscale mask workspace".into());
        }
        check_room(after.len().saturating_mul(3))?;
        let result: Vec<f32> = before
            .iter()
            .zip(after)
            .map(|(&m, p)| {
                if same_uv_pixels(&[[m, m, m, 1.]], &[p]) {
                    m
                } else {
                    uv_mask_coverage(p)
                }
            })
            .collect();
        if same_mask_pixels(before, &result) {
            return Ok(false);
        }
        let stroke = Stroke::mask(id, Delta::between(before, &result));
        self.commit_stroke(stroke)
    }
    pub fn projected_workspace(&self, source: &[[f32; 4]]) -> Result<Vec<[f32; 4]>, String> {
        self.paintable()?;
        if !valid_uv_pixels(source, self.active().pixels.len()) {
            return Err("Invalid projection snapshot dimensions/pixels".into());
        }
        let baseline = self.active().working_pixels();
        Ok(source
            .iter()
            .zip(baseline)
            .map(|(src, dst)| {
                if src[3] == 0. {
                    return dst;
                }
                let src = if self.active().meta.paint_target == UvPaintTarget::Mask {
                    let gray = uv_luminance(*src).clamp(0., src[3]);
                    [gray, gray, gray, src[3]]
                } else {
                    *src
                };
                uv_over(src, dst)
            })
            .collect())
    }
    pub fn project(&mut self, source: &[[f32; 4]]) -> Result<bool, String> {
        self.paintable()?;
        if !valid_uv_pixels(source, self.active().pixels.len()) {
            return Err("Invalid projection snapshot dimensions/pixels".into());
        }
        let output = self.projected_workspace(source)?;
        self.paint(self.document.active_layer, output)
    }
    /// Spans of the atlas changed by the last undo or redo. `None` when it also
    /// changed the layers themselves.
    pub fn exchanged(&self) -> Option<&[(usize, usize)]> {
        self.exchanged.as_deref()
    }
    pub fn exchange(&mut self, redo: bool) -> bool {
        let change = if redo {
            self.redo.pop_back()
        } else {
            self.undo.pop_back()
        };
        let Some(change) = change else {
            return false;
        };
        let target = if redo { &change.after } else { &change.before };
        let same = self.document.active_layer == target.active
            && self.document.layers.len() == target.metas.len()
            && self
                .document
                .layers
                .iter()
                .zip(&target.metas)
                .all(|(l, m)| l.meta == *m);
        self.exchanged = change
            .stroke
            .as_ref()
            .filter(|_| same && change.pixels.is_empty())
            .map(|stroke| stroke.spans().collect());
        self.apply_change(&change, redo);
        self.touch_changed(&change);
        if redo {
            self.undo.push_back(change);
        } else {
            self.redo.push_back(change);
        }
        true
    }
}

/// Copy a rectangle, packed row by row, into a plane.
fn lay_region<T: Copy>(plane: &mut [T], width: u32, (x, y, w, _): Region, part: &[T]) {
    for (row, part) in part.chunks_exact(w.max(1) as usize).enumerate() {
        let start = (y as usize + row) * width as usize + x as usize;
        plane[start..start + part.len()].copy_from_slice(part);
    }
}
/// The same for a plane that may be missing, or not wanted any more. Returns the one
/// that was replaced.
fn lay_plane<T: bytemuck::Pod + Send + Sync>(
    plane: &mut Option<Plane<T>>,
    part: Option<Vec<T>>,
    width: u32,
    region: Region,
    count: usize,
) -> Vec<T> {
    match part {
        Some(part) if part.len() < count => {
            let plane = plane.get_or_insert_with(|| Plane::even(T::zeroed(), count));
            lay_region(plane, width, region, &part);
            Vec::new()
        }
        whole => std::mem::replace(plane, whole.map(Plane::from))
            .and_then(Plane::into_spare)
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_sparse_layout_edit_leaves_other_pixels_bit_exact_and_rejects_bad_indices() {
        let mut doc = UvLayers::new(97, 63).unwrap().document().clone();
        let count = 97 * 63;
        let mut pixels = vec![[0.; 4]; count];
        let mut masks = vec![0.; count];
        for i in 0..count {
            let value = (i % 41) as f32 / 40.;
            pixels[i] = [value, 1. - value, 0.25, 1.];
            masks[i] = value;
        }
        doc.layers[0].pixels = pixels.clone().into();
        doc.layers[0].mask = Some(masks.clone().into());
        let uv = glam::Vec2::new(0.5 / 97., 0.5 / 63.);
        let original = doc.clone();
        assert!(doc.move_texels(&[(2, uv), (count as u32, uv)]).is_err());
        assert!(doc.move_texels(&[(3, glam::Vec2::NAN)]).is_err());
        assert_eq!(doc, original);
        doc.move_texels(&[(2, uv)]).unwrap();
        pixels[2] = pixels[0];
        masks[2] = masks[0];
        assert_eq!(&doc.layers[0].pixels[..], pixels);
        assert_eq!(&doc.layers[0].mask.as_ref().unwrap()[..], masks);
    }

    const MODES: [UvBlendMode; 4] = [
        UvBlendMode::Normal,
        UvBlendMode::Multiply,
        UvBlendMode::Screen,
        UvBlendMode::Overlay,
    ];
    fn near(a: [f32; 4], b: [f32; 4]) {
        for c in 0..4 {
            assert!((a[c] - b[c]).abs() < 1e-6, "{a:?} != {b:?}");
        }
    }
    #[test]
    fn blends_known_translucent_linear_reference_vectors() {
        let s = [0.08, 0.28, 0.16, 0.4];
        let b = [0.48, 0.18, 0.3, 0.6];
        for (mode, expected) in [
            (UvBlendMode::Multiply, [0.3584, 0.2704, 0.292, 0.76]),
            (UvBlendMode::Screen, [0.5216, 0.4096, 0.412, 0.76]),
            (UvBlendMode::Overlay, [0.4832, 0.3208, 0.34, 0.76]),
        ] {
            near(uv_blend_over(s, b, mode), expected);
        }
        near(
            uv_blend_over(
                [0.2, 0.7, 0.4, 1.],
                [0.8, 0.3, 0.5, 1.],
                UvBlendMode::Overlay,
            ),
            [0.68, 0.42, 0.4, 1.],
        );
        near(
            uv_blend_over(
                [0.8, 0.3, 0.5, 1.],
                [0.2, 0.7, 0.4, 1.],
                UvBlendMode::Overlay,
            ),
            [0.32, 0.58, 0.4, 1.],
        );
    }
    #[test]
    fn blends_match_two_stage_straight_reference_at_transparent_and_subnormal_edges() {
        // Independent f64 two-stage specification: blend source color into backdrop,
        // then associate and source-over. Production uses the expanded PM equation.
        for mode in MODES {
            for a in [0., f32::from_bits(1), 1e-7, 0.4, 1.] {
                for b in [0., f32::from_bits(1), 0.6, 1.] {
                    for cs in [0., 0.2, 0.5, 1.] {
                        for cb in [0., 0.3, 0.8, 1.] {
                            let src = [cs * a, cs * a, cs * a, a];
                            let dst = [cb * b, cb * b, cb * b, b];
                            let out = uv_blend_over(src, dst, mode);
                            let a = a as f64;
                            let b = b as f64;
                            let cs = if a > 0. { src[0] as f64 / a } else { 0. };
                            let cb = if b > 0. { dst[0] as f64 / b } else { 0. };
                            let blended = match mode {
                                UvBlendMode::Normal => cs,
                                UvBlendMode::Multiply => cb * cs,
                                UvBlendMode::Screen => 1. - (1. - cb) * (1. - cs),
                                UvBlendMode::Overlay => {
                                    if cb <= 0.5 {
                                        2. * cb * cs
                                    } else {
                                        1. - 2. * (1. - cb) * (1. - cs)
                                    }
                                }
                                _ => unreachable!("not one of the original modes"),
                            };
                            let mixed_source = (1. - b) * cs + b * blended;
                            let reference = (a * mixed_source + (1. - a) * b * cb) as f32;
                            near(
                                out,
                                [reference, reference, reference, (a + (1. - a) * b) as f32],
                            );
                            assert!(valid_uv_pixels(&[out], 1));
                            if mode == UvBlendMode::Normal {
                                assert!(same_uv_pixels(&[out], &[uv_over(src, dst)]));
                            }
                        }
                    }
                }
            }
            assert_eq!(
                uv_blend_over([1., 0.8, 0.6, 0.], [0.2, 0.3, 0.1, 0.5], mode),
                [0.2, 0.3, 0.1, 0.5]
            );
            assert_eq!(
                uv_blend_over([0.2, 0.3, 0.1, 0.5], [1., 0.8, 0.6, 0.], mode),
                [0.2, 0.3, 0.1, 0.5]
            );
        }
    }
    #[test]
    fn blends_opacity_visibility_lock_order_and_raw_bits_are_separate() {
        let mut l = layer();
        l.paint(0, vec![[0.48, 0.18, 0.3, 0.6]; 4]).unwrap();
        l.edit(UvLayerOp::Create("top".into())).unwrap();
        let id = l.document.active_layer;
        l.paint(id, vec![[0.16, 0.56, 0.32, 0.8]; 4]).unwrap();
        l.edit(UvLayerOp::Opacity(id, 0.5)).unwrap();
        l.edit(UvLayerOp::BlendMode(id, UvBlendMode::Overlay))
            .unwrap();
        let raw = l.active().pixels.clone();
        near(l.document.composite()[0], [0.4832, 0.3208, 0.34, 0.76]);
        l.edit(UvLayerOp::Lock(id, true)).unwrap();
        near(l.document.composite()[0], [0.4832, 0.3208, 0.34, 0.76]);
        assert!(l.project(&[[0.; 4]; 4]).is_err());
        l.edit(UvLayerOp::Visible(id, false)).unwrap();
        assert_eq!(l.document.composite()[0], [0.48, 0.18, 0.3, 0.6]);
        l.edit(UvLayerOp::Visible(id, true)).unwrap();
        l.edit(UvLayerOp::Opacity(id, 0.)).unwrap();
        assert_eq!(l.document.composite()[0], [0.48, 0.18, 0.3, 0.6]);
        l.edit(UvLayerOp::Opacity(id, 0.5)).unwrap();
        l.edit(UvLayerOp::Reorder(id, 0)).unwrap();
        near(
            l.document.composite()[0],
            uv_over([0.48, 0.18, 0.3, 0.6], [0.08, 0.28, 0.16, 0.4]),
        );
        assert!(same_uv_pixels(&raw, &l.document.layers[0].pixels));
        let replacement = vec![[0.1, 0.2, 0.3, 0.5]; 4];
        near(
            l.document.composite_active(Some(&replacement))[0],
            uv_over([0.48, 0.18, 0.3, 0.6], [0.05, 0.1, 0.15, 0.25]),
        );
    }
    #[test]
    fn blends_mode_history_noop_redo_duplicate_delete_and_policy_are_atomic() {
        let mut l = layer();
        l.paint(0, vec![[0.2, 0.1, 0.3, 0.5]; 4]).unwrap();
        let original = l.document.clone();
        l.edit(UvLayerOp::BlendMode(0, UvBlendMode::Multiply))
            .unwrap();
        let blended = l.document.clone();
        assert_eq!(blended.compositor, UV_BLEND_COMPOSITOR);
        l.exchange(false);
        assert_eq!(*l.document, original);
        assert_eq!(l.redo_count(), 1);
        assert!(
            !l.edit(UvLayerOp::BlendMode(0, UvBlendMode::Normal))
                .unwrap()
        );
        assert_eq!(l.redo_count(), 1);
        assert!(
            l.edit(UvLayerOp::BlendMode(999, UvBlendMode::Screen))
                .is_err()
        );
        assert_eq!(l.redo_count(), 1);
        l.exchange(true);
        assert_eq!(*l.document, blended);
        l.edit(UvLayerOp::Duplicate(0)).unwrap();
        let copy = l.document.active_layer;
        assert_eq!(l.active().meta.blend_mode, UvBlendMode::Multiply);
        l.edit(UvLayerOp::Delete(0)).unwrap();
        l.edit(UvLayerOp::BlendMode(copy, UvBlendMode::Normal))
            .unwrap();
        assert_eq!(l.document.compositor, UV_COMPOSITOR);
        l.exchange(false);
        assert_eq!(l.document.compositor, UV_BLEND_COMPOSITOR);
        l.edit(UvLayerOp::BlendMode(copy, UvBlendMode::Overlay))
            .unwrap();
        assert_eq!(l.redo_count(), 0);
        assert!(l.history_bytes() <= UV_HISTORY_BYTES);
    }
    #[test]
    fn blends_v3_serialization_defaults_old_mode_and_rejects_unsafe_policies() {
        let mut l = layer();
        let old = serde_json::to_value(l.document()).unwrap();
        assert!(old["layers"][0]["meta"].get("blend_mode").is_none());
        assert_eq!(
            serde_json::from_value::<UvLayersDocument>(old.clone()).unwrap(),
            *l.document()
        );
        for mode in MODES {
            l.edit(UvLayerOp::BlendMode(0, mode)).unwrap();
            let saved = serde_json::to_value(l.document()).unwrap();
            let restored: UvLayersDocument = serde_json::from_value(saved).unwrap();
            restored.validate().unwrap();
            assert_eq!(restored, *l.document());
        }
        let mut unsafe_doc = l.document.clone();
        unsafe_doc.compositor = UV_COMPOSITOR.into();
        assert!(unsafe_doc.validate().is_err());
        let mut unknown = old;
        unknown["layers"][0]["meta"]["blend_mode"] = serde_json::json!("Glow");
        assert!(serde_json::from_value::<UvLayersDocument>(unknown).is_err());
    }
    fn layer() -> UvLayers {
        UvLayers::new(2, 2).unwrap()
    }
    #[test]
    fn metadata_duplicate_delete_and_active_order_are_recoverable() {
        let mut l = layer();
        l.paint(0, vec![[0.25, 0., 0., 0.5]; 4]).unwrap();
        l.edit(UvLayerOp::Duplicate(0)).unwrap();
        let id = l.document.active_layer;
        assert!(same_uv_pixels(
            &l.active().pixels,
            &l.document.layers[0].pixels
        ));
        l.edit(UvLayerOp::Rename(id, "Details".into())).unwrap();
        l.edit(UvLayerOp::Opacity(id, 0.3)).unwrap();
        l.edit(UvLayerOp::Reorder(id, 0)).unwrap();
        l.edit(UvLayerOp::Visible(id, false)).unwrap();
        let before = l.document.clone();
        l.edit(UvLayerOp::Delete(id)).unwrap();
        assert_eq!(l.document.active_layer, 0);
        assert!(l.exchange(false));
        assert_eq!(l.document.active_layer, id);
        assert_eq!(l.document.layers[0].meta, before.layers[0].meta);
        assert!(same_uv_pixels(
            &l.document.layers[0].pixels,
            &before.layers[0].pixels
        ));
        assert!(l.exchange(true));
        assert_eq!(l.document.layers.len(), 1);
    }
    #[test]
    fn associated_composition_applies_alpha_opacity_once_and_order_matters() {
        let mut l = layer();
        l.paint(0, vec![[0.5, 0., 0., 0.5]; 4]).unwrap();
        l.edit(UvLayerOp::Create("blue".into())).unwrap();
        let id = l.document.active_layer;
        l.paint(id, vec![[0., 0., 0.5, 0.5]; 4]).unwrap();
        l.edit(UvLayerOp::Opacity(id, 0.5)).unwrap();
        assert_eq!(l.document.composite()[0], [0.375, 0., 0.25, 0.625]);
        l.edit(UvLayerOp::Reorder(id, 0)).unwrap();
        assert_eq!(l.document.composite()[0], [0.5, 0., 0.125, 0.625]);
        l.edit(UvLayerOp::Visible(0, false)).unwrap();
        assert_eq!(l.document.composite()[0], [0., 0., 0.25, 0.25]);
    }
    #[test]
    fn paint_is_found_wherever_it_was_before() {
        let mut l = layer();
        let places = || [None, Some(0), Some(2), Some(3), Some(4), Some(usize::MAX)];
        for before in places() {
            assert_eq!(l.document.painted_texel(None, before), None);
        }
        let mut pixels = vec![[0.; 4]; 4];
        pixels[2] = [0., 0.5, 0., 0.5];
        l.paint(0, pixels).unwrap();
        for before in places() {
            assert_eq!(l.document.painted_texel(None, before), Some(2));
        }
        // What is painted now counts instead of what the layer holds.
        let mut now = vec![[0.; 4]; 4];
        for before in places() {
            assert_eq!(l.document.painted_texel(Some(&now), before), None);
        }
        (now[1], now[3]) = ([0.1; 4], [0.1; 4]);
        assert_eq!(l.document.painted_texel(Some(&now), Some(3)), Some(3));
        assert_eq!(l.document.painted_texel(Some(&now), Some(2)), Some(1));
        l.edit(UvLayerOp::Visible(0, false)).unwrap();
        assert_eq!(l.document.painted_texel(Some(&now), Some(3)), None);
    }
    #[test]
    fn lock_hidden_noop_and_rejected_changes_preserve_redo_and_raw_bits() {
        let mut l = layer();
        l.paint(0, vec![[0.25, 0., 0., 0.5]; 4]).unwrap();
        l.exchange(false);
        let redo = l.redo_count();
        assert!(!l.paint(0, l.active().pixels.to_vec()).unwrap());
        assert!(l.paint(0, vec![[f32::NAN; 4]; 4]).is_err());
        assert!(l.edit(UvLayerOp::Opacity(0, f32::INFINITY)).is_err());
        assert_eq!(l.redo_count(), redo);
        l.exchange(true);
        l.edit(UvLayerOp::Lock(0, true)).unwrap();
        assert!(l.project(&vec![[0.5; 4]; 4]).is_err());
        l.edit(UvLayerOp::Lock(0, false)).unwrap();
        l.edit(UvLayerOp::Visible(0, false)).unwrap();
        assert!(l.paint(0, vec![[0.5; 4]; 4]).is_err());
    }
    #[test]
    fn explicit_projection_commits_same_selected_pixels_with_single_history_entry() {
        let mut l = layer();
        l.paint(0, vec![[0.5, 0., 0., 0.5]; 4]).unwrap();
        let before = l.active().pixels.clone();
        let count = l.undo_count();
        l.project(&vec![[0., 0., 0.5, 0.5]; 4]).unwrap();
        assert_eq!(l.undo_count(), count + 1);
        assert_eq!(l.active().pixels[0], [0.25, 0., 0.5, 0.75]);
        l.exchange(false);
        assert!(same_uv_pixels(&l.active().pixels, &before));
        l.exchange(true);
        l.edit(UvLayerOp::Create("above".into())).unwrap();
        l.project(&vec![[0., 0.5, 0., 0.5]; 4]).unwrap();
        assert_eq!(l.document.layers[0].pixels[0], [0.25, 0., 0.5, 0.75]);
    }
    #[test]
    fn document_restores_exact_transparent_bits_metadata_selection_and_fresh_history() {
        let mut l = layer();
        let pixels = vec![[-0., 0.25, 0.125, 0.]; 4];
        l.paint(0, pixels.clone()).unwrap();
        l.edit(UvLayerOp::Create("top".into())).unwrap();
        l.edit(UvLayerOp::Lock(1, true)).unwrap();
        let json = serde_json::to_string(l.document()).unwrap();
        let restored = UvLayers::restore(serde_json::from_str(&json).unwrap()).unwrap();
        assert_eq!(restored.document.active_layer, 1);
        assert_eq!(restored.document.layers[1].meta, l.document.layers[1].meta);
        assert!(same_uv_pixels(&restored.document.layers[0].pixels, &pixels));
        assert_eq!(restored.undo_count(), 0);
    }
    #[test]
    fn metadata_history_has_bounded_entries_and_no_pixel_copies() {
        let mut l = UvLayers::new(256, 256).unwrap();
        for i in 0..200 {
            l.edit(UvLayerOp::Rename(0, format!("name{i}"))).unwrap();
        }
        assert_eq!(l.undo_count(), UV_HISTORY_ENTRIES);
        assert_eq!(l.evicted(), 72);
        assert!(l.history_bytes() < 50_000);
        assert!(l.edit(UvLayerOp::Delete(0)).is_err());
        assert_eq!(l.undo_count(), 128);
    }
    #[test]
    fn identities_never_reuse_after_undo_and_accepted_new_edit_clears_redo() {
        let mut l = layer();
        l.edit(UvLayerOp::Create("a".into())).unwrap();
        l.exchange(false);
        assert_eq!(l.redo_count(), 1);
        l.edit(UvLayerOp::Create("b".into())).unwrap();
        assert_eq!(l.document.active_layer, 2);
        assert_eq!(l.redo_count(), 0);
    }
    #[test]
    fn malformed_layers_are_refused_before_restoration() {
        let mut d = layer().document.clone();
        d.compositor = "unknown".into();
        assert!(UvLayers::restore(d).is_err());
        let mut d = layer().document.clone();
        d.active_layer = 99;
        assert!(d.validate().is_err());
    }
    #[test]
    fn many_layers_restore_and_remain_editable_beyond_the_undo_window() {
        let mut l = UvLayers::new(16, 16).unwrap();
        for i in 1..=256 {
            l.edit(UvLayerOp::Create(format!("Layer {i}"))).unwrap();
        }
        l.paint(256, vec![[0.25, 0.5, 0., 1.]; 256]).unwrap();
        assert!(l.history_bytes() <= UV_HISTORY_BYTES);
        let mut reopened = UvLayers::restore(l.document().clone()).unwrap();
        assert_eq!(reopened.document(), l.document());
        reopened.edit(UvLayerOp::Delete(256)).unwrap();
        assert!(reopened.exchange(false));
        assert_eq!(reopened.document(), l.document());
        reopened.edit(UvLayerOp::Duplicate(256)).unwrap();
        assert_eq!(reopened.active().meta.id, 257);
        assert_eq!(reopened.active().pixels[0], [0.25, 0.5, 0., 1.]);
    }
    #[test]
    fn constructor_preflights_before_allocation_and_selection_keeps_redo() {
        assert!(UvLayers::new(u32::MAX, u32::MAX).is_err());
        let mut l = layer();
        l.edit(UvLayerOp::Create("b".into())).unwrap();
        l.paint(1, vec![[0.5; 4]; 4]).unwrap();
        l.exchange(false);
        l.edit(UvLayerOp::Select(0)).unwrap();
        assert_eq!(l.redo_count(), 1);
        assert!(l.exchange(true));
        assert_eq!(l.document.layers[1].pixels[0], [0.5; 4]);
    }
    #[test]
    fn latent_transparent_source_and_destination_do_not_become_visible() {
        assert_eq!(
            uv_over([1., 0., 0., 0.], [0., 0., 0.5, 0.5]),
            [0., 0., 0.5, 0.5]
        );
        assert_eq!(
            uv_over([0., 0., 0.5, 0.5], [1., 0., 0., 0.]),
            [0., 0., 0.5, 0.5]
        );
        let mut l = layer();
        l.paint(0, vec![[1., 0., 0., 0.]; 4]).unwrap();
        l.project(&vec![[0., 0., 0.5, 0.5]; 4]).unwrap();
        assert_eq!(l.active().pixels[0], [0., 0., 0.5, 0.5]);
        l.exchange(false);
        assert_eq!(l.active().pixels[0], [1., 0., 0., 0.]);
    }
}

#[cfg(test)]
mod mask_tests {
    use super::*;
    fn masked() -> UvLayers {
        let mut l = UvLayers::new(2, 2).unwrap();
        l.paint(0, vec![[0.2, 0.3, 0.1, 0.5]; 4]).unwrap();
        l.edit(UvLayerOp::AddMask(0)).unwrap();
        l.edit(UvLayerOp::PaintTarget(0, UvPaintTarget::Mask))
            .unwrap();
        l
    }
    #[test]
    fn mask_compositor_scales_associated_rgba_then_opacity_for_all_modes() {
        let mut l = masked();
        l.edit(UvLayerOp::Create("top".into())).unwrap();
        l.paint(1, vec![[0.08, 0.28, 0.16, 0.4]; 4]).unwrap();
        l.edit(UvLayerOp::AddMask(1)).unwrap();
        l.edit(UvLayerOp::PaintTarget(1, UvPaintTarget::Mask))
            .unwrap();
        l.paint(1, vec![[0.25, 0.25, 0.25, 1.]; 4]).unwrap();
        l.edit(UvLayerOp::Opacity(1, 0.5)).unwrap();
        for mode in [
            UvBlendMode::Normal,
            UvBlendMode::Multiply,
            UvBlendMode::Screen,
            UvBlendMode::Overlay,
        ] {
            l.edit(UvLayerOp::BlendMode(1, mode)).unwrap();
            let expected = uv_blend_over([0.01, 0.035, 0.02, 0.05], [0.2, 0.3, 0.1, 0.5], mode);
            for p in l.document().composite() {
                for c in 0..4 {
                    assert!((p[c] - expected[c]).abs() < 1e-7);
                }
            }
            let zero = vec![[0., 0., 0., 1.]; 4];
            assert_eq!(
                l.document().composite_active(Some(&zero)),
                vec![[0.2, 0.3, 0.1, 0.5]; 4]
            );
            l.edit(UvLayerOp::MaskEnabled(1, false)).unwrap();
            assert_eq!(
                l.document().composite(),
                vec![uv_blend_over([0.04, 0.14, 0.08, 0.2], [0.2, 0.3, 0.1, 0.5], mode); 4]
            );
            l.edit(UvLayerOp::MaskEnabled(1, true)).unwrap();
            l.edit(UvLayerOp::PaintTarget(1, UvPaintTarget::Mask))
                .unwrap();
        }
    }
    #[test]
    fn mask_untouched_bits_noops_erase_and_rejection_preserve_redo() {
        let mut d = masked().document().clone();
        d.layers[0].mask =
            Some(vec![-0., f32::from_bits(1), f32::from_bits(0x3eaaaaab), 1.].into());
        let mut l = UvLayers::restore(d).unwrap();
        let before = l.active().mask.clone().unwrap();
        let mut pixels = l.active().working_pixels();
        assert!(!l.paint(0, pixels.clone()).unwrap());
        pixels[3] = [0., 0., 0., 1.];
        assert!(l.paint(0, pixels).unwrap());
        for i in 0..3 {
            assert_eq!(
                l.active().mask.as_ref().unwrap()[i].to_bits(),
                before[i].to_bits()
            );
        }
        assert!(l.exchange(false));
        assert!(!l.paint(0, l.active().working_pixels()).unwrap());
        let mut invalid = l.active().working_pixels();
        invalid[1] = [1., 0., 0., 1.];
        assert!(l.paint(0, invalid).is_err());
        assert_eq!((l.undo_count(), l.redo_count()), (0, 1));
        assert!(l.exchange(true));
        let mut erased = l.active().working_pixels();
        erased[3] = [0., 0., 0., 0.4];
        l.paint(0, erased).unwrap();
        assert_eq!(l.active().mask.as_ref().unwrap()[3], 0.6);
        assert!(same_uv_pixels(
            &l.active().pixels,
            &vec![[0.2, 0.3, 0.1, 0.5]; 4]
        ));
    }
    #[test]
    fn mask_projection_skips_transparent_latent_rgb_and_uses_linear_brightness() {
        let mut l = masked();
        l.paint(0, vec![[0.25, 0.25, 0.25, 1.]; 4]).unwrap();
        let raw = l.active().pixels.clone();
        let n = l.undo_count();
        assert!(!l.project(&[[1., 0.7, 0.9, 0.]; 4]).unwrap());
        assert_eq!(l.undo_count(), n);
        l.project(&[[0.4, 0.1, 0.2, 0.5]; 4]).unwrap();
        let expected = 0.2126 * 0.4 + 0.7152 * 0.1 + 0.0722 * 0.2 + 0.25 * 0.5;
        for &m in l.active().mask.as_ref().unwrap() {
            assert!((m - expected).abs() < 1e-7);
        }
        assert_eq!(l.active().pixels, raw);
        assert!(l.exchange(false));
        assert_eq!(l.active().mask, Some(vec![0.25; 4].into()));
    }
    #[test]
    fn mask_lifecycle_selection_and_scalar_history_are_atomic() {
        let mut l = masked();
        let raw_ptr = l.active().pixels.as_ptr();
        let mask_ptr = l.active().mask.as_ref().unwrap().as_ptr();
        l.edit(UvLayerOp::Opacity(0, 0.5)).unwrap();
        assert_eq!(l.active().pixels.as_ptr(), raw_ptr);
        assert_eq!(l.active().mask.as_ref().unwrap().as_ptr(), mask_ptr);
        l.clear_history();
        let layout_bytes = l.layout().bytes() * 2;
        l.paint(0, vec![[0.3, 0.3, 0.3, 1.]; 4]).unwrap();
        assert_eq!(
            l.history_bytes(),
            layout_bytes + 4 * 8 + size_of::<(usize, usize)>()
        );
        let painted = l.document().clone();
        assert!(l.exchange(false));
        l.edit(UvLayerOp::PaintTarget(0, UvPaintTarget::Color))
            .unwrap();
        assert_eq!(l.redo_count(), 1);
        assert!(l.exchange(true));
        assert_eq!(l.document(), &painted);
        l.edit(UvLayerOp::Duplicate(0)).unwrap();
        assert_eq!(l.active().mask, Some(vec![0.3; 4].into()));
        l.edit(UvLayerOp::Delete(1)).unwrap();
        assert!(l.exchange(false));
        assert_eq!(l.active().meta.id, 1);
        let before = l.document().clone();
        l.edit(UvLayerOp::RemoveMask(1)).unwrap();
        assert!(l.active().mask.is_none());
        assert_eq!(l.active().meta.paint_target, UvPaintTarget::Color);
        assert!(l.exchange(false));
        assert_eq!(l.document(), &before);
        l.edit(UvLayerOp::MaskEnabled(1, false)).unwrap();
        assert_eq!(l.active().mask, Some(vec![0.3; 4].into()));
        assert_eq!(l.active().meta.paint_target, UvPaintTarget::Color);
        assert!(
            l.edit(UvLayerOp::PaintTarget(1, UvPaintTarget::Mask))
                .is_err()
        );
        assert!(l.exchange(false));
        assert_eq!(l.document(), &before);
        assert_eq!(l.redo_count(), 1);
        l.edit(UvLayerOp::Select(0)).unwrap();
        assert_eq!(l.redo_count(), 1);
        l.paint(0, vec![[0.5, 0.5, 0.5, 1.]; 4]).unwrap();
        assert_eq!(l.redo_count(), 0);
    }
    #[test]
    fn mask_documents_require_explicit_policy_and_validate_before_install() {
        let legacy = UvLayers::new(2, 2).unwrap().document().clone();
        let json = serde_json::to_string(&legacy).unwrap();
        assert!(!json.contains("mask"));
        assert!(!json.contains("paint_target"));
        assert_eq!(
            serde_json::from_str::<UvLayersDocument>(&json).unwrap(),
            legacy
        );
        let good = masked().document().clone();
        assert_eq!(good.compositor, UV_MASK_COMPOSITOR);
        let json = serde_json::to_string(&good).unwrap();
        assert_eq!(
            serde_json::from_str::<UvLayersDocument>(&json).unwrap(),
            good
        );
        for kind in 0..6 {
            let mut bad = good.clone();
            match kind {
                0 => bad.compositor = UV_BLEND_COMPOSITOR.into(),
                1 => bad.layers[0].mask = Some(vec![1.; 3].into()),
                2 => bad.layers[0].mask.as_mut().unwrap()[0] = f32::NAN,
                3 => bad.layers[0].mask.as_mut().unwrap()[0] = 1.1,
                4 => bad.layers[0].mask = None,
                _ => bad.layers[0].meta.mask_enabled = false,
            }
            assert!(UvLayers::restore(bad).is_err());
        }
    }
    #[test]
    fn strokes_on_a_large_layer_keep_a_deep_history() {
        let (width, height) = (1024usize, 1024);
        let mut l = UvLayers::new(width as u32, height as u32).unwrap();
        for stroke in 0..100 {
            let mut pixels = l.active().pixels.to_vec();
            for y in 0..40 {
                for x in 0..40 {
                    pixels[(y + stroke * 9) * width + x + stroke] =
                        [stroke as f32 / 200.0, 0.0, 0.1, 0.5];
                }
            }
            assert!(l.paint(0, pixels).unwrap());
        }
        assert_eq!((l.undo_count(), l.evicted()), (100, 0));
        assert!(l.history_bytes() < 100 * 1600 * 36);
        let painted = l.active().pixels.clone();
        while l.exchange(false) {}
        assert!(l.active().pixels.iter().flatten().all(|v| *v == 0.0));
        while l.exchange(true) {}
        assert!(same_uv_pixels(&l.active().pixels, &painted));
    }
    #[test]
    fn strokes_committed_by_block_equal_whole_surface_commits() {
        let block = |x, y| ChangedBlock {
            x,
            y,
            width: 32,
            height: 32,
            before: Vec::new(),
            coverage: Vec::new(),
            relief: Vec::new(),
        };
        for mask in [false, true] {
            let mut whole = UvLayers::new(96, 64).unwrap();
            if mask {
                whole.edit(UvLayerOp::AddMask(0)).unwrap();
                whole
                    .edit(UvLayerOp::PaintTarget(0, UvPaintTarget::Mask))
                    .unwrap();
            }
            let mut blocks = UvLayers::restore(whole.document().clone()).unwrap();
            let mut work = whole.active().working_pixels();
            for y in 20..50 {
                for x in 25..60 {
                    let v = (x + y) as f32 / 200.;
                    work[y * 96 + x] = [v, v, v, 1.];
                }
            }
            let target = whole.active().meta.paint_target;
            assert!(whole.paint(0, work.clone()).unwrap());
            let touched = [block(0, 0), block(32, 0), block(0, 32), block(32, 32)];
            assert!(
                blocks
                    .paint_blocks(0, target, &work, &touched, &StrokeStyle::default())
                    .unwrap()
            );
            assert_eq!(whole.document(), blocks.document());
            assert!(
                !blocks
                    .paint_blocks(0, target, &work, &touched, &StrokeStyle::default())
                    .unwrap()
            );
            assert!(blocks.exchange(false) && whole.exchange(false));
            assert_eq!(whole.document(), blocks.document());
        }
    }
    #[test]
    fn height_adds_up_over_strokes_and_layers_and_undoes_with_them() {
        use crate::stroke_paint::{BrushEffect, BrushTexel};
        use crate::tiles::TiledSurface;
        const ALL: (u32, u32, u32, u32) = (0, 0, 40, 40);
        const SPOT: usize = 20 * 40 + 20;
        // One dab over the left half, as a brush with these settings lays it.
        fn run(layers: &mut UvLayers, style: StrokeStyle, flow: f32) -> bool {
            let mut target = TiledSurface::new(40, 40, 32);
            let work = layers.active().working_pixels();
            target.surface_mut().pixels_mut().copy_from_slice(&work);
            let texels: Vec<_> = (0..1600u32)
                .filter(|i| i % 40 <= 20)
                .map(|index| BrushTexel {
                    index,
                    coverage: 1.,
                    position: glam::Vec2::new((index % 40) as f32, (index / 40) as f32) / 20. - 1.,
                })
                .collect();
            let mut stroke = StrokePaint::default();
            stroke.begin(style, 40, 40);
            let plane = layers.active().height.clone().unwrap_or_default();
            stroke.dab(&mut target, &texels, [1.; 4], flow, 0, &[]);
            stroke.dab_height(&mut target, &plane, &texels, flow, 0, &[]);
            let shown = layers.document().height_region(None, Some(&stroke), ALL);
            let id = layers.document().active_layer;
            let work = target.surface().pixels().to_vec();
            let blocks = stroke.finish();
            let changed = layers
                .paint_blocks(id, UvPaintTarget::Color, &work, &blocks, &style)
                .unwrap();
            let kept = layers.document().height_region(None, None, ALL);
            assert_eq!(shown.values, kept.values, "{:?}", style.effect);
            changed
        }
        let sum = |l: &UvLayers| l.document().height_region(None, None, ALL).values[SPOT];
        let style = |effect, height, level| StrokeStyle {
            effect,
            color: false,
            height: Some(HeightPaint { height, level }),
            ..Default::default()
        };
        let mut layers = UvLayers::new(40, 40).unwrap();
        let empty = layers.document().clone();
        assert!(run(&mut layers, style(BrushEffect::Paint, 0.2, false), 1.));
        assert!(run(&mut layers, style(BrushEffect::Paint, 0.2, false), 0.5));
        assert!((sum(&layers) - 0.3).abs() < 1e-6);
        assert!(layers.active().pixels.iter().all(|p| *p == [0.; 4]));
        assert!(run(&mut layers, style(BrushEffect::Paint, -0.1, true), 1.));
        assert_eq!(sum(&layers), -0.1);
        // Blurring softens the step beside the spot; sharpening acts there too.
        let before = layers.active().height.clone().unwrap();
        assert!(run(&mut layers, style(BrushEffect::Blur, 0., false), 1.));
        assert_ne!(layers.active().height.as_ref().unwrap(), &before);
        // Another layer adds, weakened by its opacity; hidden it adds nothing.
        let below = sum(&layers);
        layers.edit(UvLayerOp::Create("Bumps".into())).unwrap();
        let top = layers.document().active_layer;
        assert!(run(&mut layers, style(BrushEffect::Paint, 0.4, false), 1.));
        layers.edit(UvLayerOp::Opacity(top, 0.5)).unwrap();
        assert!((sum(&layers) - below - 0.2).abs() < 1e-6);
        let both = sum(&layers);
        layers.edit(UvLayerOp::MergeDown(top)).unwrap();
        assert!((sum(&layers) - both).abs() < 1e-6);
        assert!(run(
            &mut layers,
            StrokeStyle {
                effect: BrushEffect::Erase,
                ..Default::default()
            },
            1.
        ));
        assert_eq!(sum(&layers), 0.);
        // Saved and opened again, and undone to nothing.
        let json = serde_json::to_string(layers.document()).unwrap();
        let opened: UvLayersDocument = serde_json::from_str(&json).unwrap();
        assert_eq!(&opened, layers.document());
        UvLayers::restore(opened).unwrap();
        while layers.exchange(false) {}
        assert_eq!(layers.document().layers, empty.layers);
        assert_eq!(layers.document().compositor, empty.compositor);
        while layers.exchange(true) {}
        assert_eq!(sum(&layers), 0.);
        assert!(layers.document().has_height());
        for bad in [f32::NAN, f32::INFINITY, 1.0e9] {
            let mut document = layers.document().clone();
            document.layers[0].height.as_mut().unwrap()[3] = bad;
            assert!(UvLayers::restore(document).is_err());
        }
    }
    #[test]
    fn a_stroke_carries_its_material_and_undoes_with_it() {
        use crate::material::MaterialPaint;
        use crate::stroke_paint::BrushTexel;
        use crate::tiles::TiledSurface;
        const ALL: (u32, u32, u32, u32) = (0, 0, 40, 40);
        let mut layers = UvLayers::new(40, 40).unwrap();
        let clear = layers.document().clone();
        let mut target = TiledSurface::new(40, 40, 32);
        let mut stroke = StrokePaint::default();
        let mut run = |layers: &mut UvLayers, style: StrokeStyle, flow: f32| {
            let texels: Vec<_> = (0..20)
                .map(|x| BrushTexel {
                    index: 35 * 40 + 20 + x,
                    coverage: 1.,
                    position: glam::Vec2::ZERO,
                })
                .collect();
            stroke.begin(style, 40, 40);
            stroke.dab(&mut target, &texels, [1., 0., 0., 1.], flow, 0, &[]);
            let shown = layers.document().material_region(
                Some(target.surface().pixels()),
                Some(&stroke),
                ALL,
            );
            let blocks = stroke.finish();
            let work = target.surface().pixels();
            let changed = layers
                .paint_blocks(0, UvPaintTarget::Color, work, &blocks, &style)
                .unwrap();
            assert_eq!(shown, layers.document().material_region(None, None, ALL));
            layers.document().validate().unwrap();
            changed
        };
        let metal = StrokeStyle {
            opacity: 0.5,
            color: false,
            material: MaterialPaint {
                roughness: Some(0.2),
                metallic: Some(1.),
            },
            ..Default::default()
        };
        assert!(run(&mut layers, metal, 1.));
        let texel = 35 * 40 + 25;
        let plane = layers.active().material.as_ref().unwrap();
        assert_eq!(plane[texel], [0.1, 0.5, 0.5, 0.5]);
        assert_eq!(plane[texel - 10], [0.; 4]);
        assert!(same_uv_pixels(
            &layers.active().pixels,
            &clear.layers[0].pixels
        ));
        assert_eq!(layers.document().compositor, UV_FULL_COMPOSITOR);
        let painted = layers.document().clone();
        // Colour alone leaves the material; erasing takes both.
        assert!(run(&mut layers, StrokeStyle::default(), 1.));
        assert_eq!(layers.active().material, painted.layers[0].material);
        let erase = StrokeStyle {
            effect: crate::stroke_paint::BrushEffect::Erase,
            ..Default::default()
        };
        assert!(run(&mut layers, erase, 1.));
        assert_eq!(layers.active().material.as_ref().unwrap()[texel], [0.; 4]);
        assert_eq!(layers.active().pixels[texel], [0.; 4]);
        assert!(layers.exchange(false) && layers.exchange(false));
        assert_eq!(layers.document(), &painted);
        assert!(layers.exchange(false));
        assert_eq!(layers.document(), &clear);
        assert!(layers.exchange(true));
        assert_eq!(layers.document(), &painted);
        // Whole layers keep it too.
        layers.edit(UvLayerOp::Duplicate(0)).unwrap();
        layers.edit(UvLayerOp::Opacity(1, 0.5)).unwrap();
        let picture = layers.document().material_region(None, None, ALL);
        layers.edit(UvLayerOp::MergeDown(1)).unwrap();
        let merged = layers.document().material_region(None, None, ALL);
        for (a, b) in merged.iter().flatten().zip(picture.iter().flatten()) {
            assert!((a - b).abs() < 1e-6);
        }
        layers.document().validate().unwrap();
        while layers.exchange(false) {}
        assert_eq!(layers.document().layers, clear.layers);
        let text = serde_json::to_string(&painted).unwrap();
        assert_eq!(
            serde_json::from_str::<UvLayersDocument>(&text).unwrap(),
            painted
        );
    }
    #[test]
    fn a_fill_lays_material_inside_its_coverage() {
        use crate::material::MaterialPaint;
        let mut layers = UvLayers::new(2, 1).unwrap();
        let style = StrokeStyle {
            material: MaterialPaint {
                roughness: Some(0.5),
                metallic: None,
            },
            ..Default::default()
        };
        let red = [1., 0., 0., 1.];
        assert!(
            layers
                .fill(&style, |i| [1., 0.][i], |p, _, _| p[0] = red)
                .unwrap()
        );
        assert_eq!(layers.active().pixels, [red, [0.; 4]]);
        let plane = layers.active().material.as_ref().unwrap();
        assert_eq!(plane, &[[0.5, 1., 0., 0.], [0.; 4]]);
        assert!(!layers.fill(&style, |i| [1., 0.][i], |_, _, _| {}).unwrap());
        assert!(layers.exchange(false));
        assert!(layers.active().material.is_none());
    }
    #[test]
    fn merging_down_keeps_the_picture_and_undoes() {
        let mut l = UvLayers::new(2, 2).unwrap();
        l.paint(0, vec![[0.4, 0.2, 0.1, 0.5]; 4]).unwrap();
        l.edit(UvLayerOp::Opacity(0, 0.8)).unwrap();
        l.edit(UvLayerOp::Create("top".into())).unwrap();
        l.paint(1, vec![[0.1, 0.5, 0.3, 0.6]; 4]).unwrap();
        l.edit(UvLayerOp::BlendMode(1, UvBlendMode::SoftLight))
            .unwrap();
        l.edit(UvLayerOp::AddMask(1)).unwrap();
        l.edit(UvLayerOp::PaintTarget(1, UvPaintTarget::Mask))
            .unwrap();
        l.paint(1, vec![[0.7, 0.7, 0.7, 1.]; 4]).unwrap();
        assert_eq!(l.document().compositor, UV_FULL_COMPOSITOR);
        l.document().validate().unwrap();
        let before = l.document().clone();
        let picture = before.composite();
        assert!(l.edit(UvLayerOp::MergeDown(0)).is_err());
        assert!(l.edit(UvLayerOp::MergeDown(1)).unwrap());
        assert_eq!(l.document().layers.len(), 1);
        for (a, b) in l.document().composite().iter().zip(&picture) {
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6));
        }
        l.document().validate().unwrap();
        assert!(l.exchange(false));
        assert_eq!(l.document().layers, before.layers);
        assert_eq!(l.document().compositor, UV_FULL_COMPOSITOR);
    }
    #[test]
    fn pixel_edits_keep_locked_alpha_and_reach_the_mask() {
        let mut l = UvLayers::new(2, 1).unwrap();
        l.paint(0, vec![[0.5, 0., 0., 0.5], [0.; 4]]).unwrap();
        l.edit(UvLayerOp::AlphaLock(0, true)).unwrap();
        l.edit_pixels(|p, _, _| p.fill([0., 1., 0., 1.])).unwrap();
        assert_eq!(l.active().pixels, [[0., 0.5, 0., 0.5], [0.; 4]]);
        l.edit(UvLayerOp::AddMask(0)).unwrap();
        l.edit(UvLayerOp::PaintTarget(0, UvPaintTarget::Mask))
            .unwrap();
        l.edit_pixels(|p, _, _| p[1] = [0.25, 0.25, 0.25, 1.])
            .unwrap();
        assert_eq!(l.active().mask, Some(vec![1., 0.25].into()));
    }
    #[test]
    fn layer_bytes_follow_the_address_space() {
        let limits = Limits::default();
        if usize::BITS > 32 {
            // More than the old four GiB allowance. No texels allocated.
            assert!(limits.check_room((1 << 30) + 1).is_ok());
        }
        assert!(limits.check_room(usize::MAX).is_err());
        assert!(check_room(usize::MAX).is_err());
    }
    #[test]
    fn full_layers_refuse_more_and_change_nothing() {
        use crate::material::MaterialPaint;
        let mut l = UvLayers::new(4, 2).unwrap();
        l.edit(UvLayerOp::AddMask(0)).unwrap();
        l.edit(UvLayerOp::Create("top".into())).unwrap();
        // A mask takes a quarter of what colour does.
        assert_eq!(l.document().value_count(), 8 * (4 + 1 + 4));
        l.limits.values = 8 * 10;
        let (d, n) = (l.document().clone(), l.undo_count());
        let live = LiveLayer {
            graph: Some(crate::procedural::built_in_materials()[0].graph()),
            ..Default::default()
        };
        for op in [
            UvLayerOp::Create("overflow".into()),
            UvLayerOp::Duplicate(0),
            UvLayerOp::CreateLive("overflow".into(), live),
        ] {
            let refusal = l.edit(op).unwrap_err();
            assert!(refusal.contains("Merge layers"), "{refusal}");
        }
        let style = StrokeStyle {
            material: MaterialPaint {
                roughness: Some(0.5),
                metallic: None,
            },
            ..Default::default()
        };
        assert!(l.admits(&style).unwrap_err().contains("no room"));
        assert_eq!(l.document(), &d);
        assert_eq!(l.undo_count(), n);
        // One more mask is just what fits.
        l.edit(UvLayerOp::AddMask(1)).unwrap();
        assert_eq!(l.document().value_count(), l.limits.values);
    }
    #[test]
    fn a_step_larger_than_the_history_is_still_undone() {
        let mut l = UvLayers::new(4, 2).unwrap();
        l.edit(UvLayerOp::Create("top".into())).unwrap();
        l.paint(1, vec![[1., 0., 0., 1.]; 8]).unwrap();
        l.limits.history = 100;
        l.edit(UvLayerOp::Delete(1)).unwrap();
        assert!(l.history_bytes() > 100);
        assert_eq!((l.undo_count(), l.document().layers.len()), (1, 1));
        assert!(l.exchange(false));
        assert_eq!(l.document().layers[1].pixels[0], [1., 0., 0., 1.]);
        l.limits.step = 100;
        let refusal = l.edit(UvLayerOp::Delete(1)).unwrap_err();
        assert!(refusal.contains("smaller texture"), "{refusal}");
        assert_eq!(l.document().layers.len(), 2);
    }
    #[test]
    fn masks_share_the_history_entry_cap() {
        let mut small = masked();
        // Use valid opaque grayscale workspaces for retained scalar strokes.
        for n in 0..300 {
            let m = if n % 2 == 0 { 0. } else { 1. };
            small.paint(0, vec![[m, m, m, 1.]; 4]).unwrap();
        }
        assert_eq!(small.undo_count(), UV_HISTORY_ENTRIES);
        assert!(small.evicted() > 0);
        assert!(small.history_bytes() <= UV_HISTORY_BYTES);
    }
}
