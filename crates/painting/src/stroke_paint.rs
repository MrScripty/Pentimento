//! What a brush does to the texels under it, for canvases and 3D surfaces alike.
//!
//! The caller finds the covered texels and where each one lies on the brush. A
//! [`StrokePaint`] then lays colour, erases, or reworks what is already there.
//! Tools that move or compare paint do so on the brush itself, so on an object
//! they work across UV seams and know nothing about the UV layout.

use glam::Vec2;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

use crate::blend::{LayerBlend, blend_inside, blend_over};
use crate::material::MaterialPaint;
use crate::relief::{HeightPaint, valid_height};
use crate::threads;
use crate::tiles::TiledSurface;

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrushEffect {
    #[default]
    Paint,
    Erase,
    Smudge,
    Blur,
    Sharpen,
    Clone,
    Dodge,
    Burn,
}

impl BrushEffect {
    /// Needs its neighbourhood on the brush, not only the texel itself.
    pub fn reads_brush(self) -> bool {
        matches!(
            self,
            Self::Smudge | Self::Blur | Self::Sharpen | Self::Clone
        )
    }
    /// Changes paint, but adds none.
    pub fn needs_paint(self) -> bool {
        !matches!(self, Self::Paint | Self::Clone)
    }
    /// Dabs that rework paint must overlap closely to look continuous.
    pub fn widest_spacing(self) -> f32 {
        match self {
            Self::Smudge => 0.08,
            Self::Blur | Self::Sharpen | Self::Clone | Self::Dodge | Self::Burn => 0.15,
            Self::Paint | Self::Erase => 1.0,
        }
    }
}

/// One texel under a dab.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushTexel {
    pub index: u32,
    pub coverage: f32,
    /// Place on the brush in radii, before the tip's own rotation.
    pub position: Vec2,
}

/// Settings that hold for a whole stroke.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeStyle {
    pub effect: BrushEffect,
    /// Most the stroke may cover, however often it crosses itself.
    pub opacity: f32,
    pub blend: LayerBlend,
    /// Recolour existing paint only.
    pub alpha_lock: bool,
    /// Whether colour changes at all; without it only the material does.
    pub color: bool,
    /// Roughness and metalness laid by painting, or removed by erasing.
    pub material: MaterialPaint,
    /// Height laid by painting. Tools that rework paint rework height if it is set.
    pub height: Option<HeightPaint>,
}
impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            effect: BrushEffect::Paint,
            opacity: 1.0,
            blend: LayerBlend::Normal,
            alpha_lock: false,
            color: true,
            material: MaterialPaint::default(),
            height: None,
        }
    }
}

impl StrokeStyle {
    /// Whether the stroke changes the material of a layer that has some or none.
    pub fn changes_material(&self, has_material: bool) -> bool {
        match self.effect {
            BrushEffect::Paint => !self.material.is_empty(),
            BrushEffect::Erase => has_material && !self.alpha_lock,
            _ => false,
        }
    }
    /// A texel's material after the stroke covered it. `paint` is the strength of
    /// the layer's colour there, which confines strokes that keep to it.
    pub fn material_after(&self, before: [f32; 4], coverage: f32, paint: f32) -> [f32; 4] {
        match self.effect {
            BrushEffect::Paint if self.alpha_lock => self.material.over(before, coverage * paint),
            BrushEffect::Paint => self.material.over(before, coverage),
            BrushEffect::Erase if !self.alpha_lock => before.map(|v| v * (1.0 - coverage).max(0.0)),
            _ => before,
        }
    }
    /// Whether the stroke takes away from the shading of a layer that has some or none.
    /// Paint lies on it and changes nothing about it.
    pub fn changes_shading(&self, has_shading: bool) -> bool {
        self.effect == BrushEffect::Erase && has_shading && !self.alpha_lock
    }
    /// Whether the stroke changes the height of a layer that has some or none.
    pub fn changes_height(&self, has_height: bool) -> bool {
        match self.effect {
            BrushEffect::Paint | BrushEffect::Clone => self.height.is_some(),
            BrushEffect::Erase => has_height && !self.alpha_lock,
            BrushEffect::Dodge | BrushEffect::Burn => false,
            _ => has_height && self.height.is_some(),
        }
    }
    /// Whether height follows the stroke's coverage, or is worked out dab by dab.
    pub fn lays_height(&self) -> bool {
        matches!(self.effect, BrushEffect::Paint | BrushEffect::Erase)
    }
    /// A texel's height after a stroke that lays or erases covered it.
    pub fn height_after(&self, before: f32, coverage: f32, paint: f32) -> f32 {
        match (self.effect, self.height) {
            (BrushEffect::Paint, Some(height)) => {
                let k = if self.alpha_lock { paint } else { 1.0 };
                height.over(before, coverage * k)
            }
            (BrushEffect::Erase, _) if !self.alpha_lock => before * (1.0 - coverage).max(0.0),
            _ => before,
        }
    }
}

const BLOCK: u32 = 32;
const BLOCK_TEXELS: usize = (BLOCK * BLOCK) as usize;
const NONE: u32 = u32::MAX;
/// Texels under a dab from which another thread pays for itself.
const PARALLEL_TEXELS: usize = 30_000;

/// Texels as they were before the stroke, with the paint it has laid since.
struct Block {
    index: u32,
    before: Vec<[f32; 4]>,
    /// Associated colour; empty for effects that rework pixels in place.
    laid: Vec<[f32; 4]>,
    /// Height as the stroke has reworked it; empty if it has not.
    relief: Vec<f32>,
}

impl Block {
    /// Lay `amount` of a colour on one texel and return what it then shows. The
    /// colour is associated: its alpha scales the amount too.
    fn add(&mut self, offset: usize, c: [f32; 4], amount: f32, style: &StrokeStyle) -> [f32; 4] {
        let laid = &mut self.laid[offset];
        let rest = 1.0 - amount * c[3];
        for i in 0..4 {
            laid[i] = c[i] * amount + laid[i] * rest;
        }
        let before = self.before[offset];
        let shown = laid.map(|v| v * style.opacity);
        if !style.color {
            before
        } else if style.effect == BrushEffect::Erase {
            if style.alpha_lock {
                before
            } else {
                before.map(|v| v * (1.0 - shown[3]).max(0.0))
            }
        } else if style.alpha_lock {
            blend_inside(shown, before, style.blend)
        } else {
            blend_over(shown, before, style.blend)
        }
    }
}

/// State of the stroke in progress. Memory follows the area painted.
#[derive(Default)]
pub struct StrokePaint {
    style: StrokeStyle,
    width: u32,
    height: u32,
    slots: Vec<u32>,
    blocks: Vec<Block>,
    /// One brush memory for each mirrored copy of the brush.
    copies: Vec<Carried>,
    /// Some dab lay on paint that was there already.
    met_paint: bool,
    source: BrushGrid,
    blurred: BrushGrid,
}

/// A changed rectangle and the texels it held before the stroke.
pub struct ChangedBlock {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub before: Vec<[f32; 4]>,
    /// How far the stroke covered each texel; empty if it reworked them in place.
    pub coverage: Vec<f32>,
    /// The height the stroke left; empty if it follows the coverage or is unchanged.
    pub relief: Vec<f32>,
}

impl StrokePaint {
    pub fn begin(&mut self, style: StrokeStyle, width: u32, height: u32) {
        self.style = style;
        (self.width, self.height) = (width, height);
        self.slots.clear();
        self.slots.resize(
            (width.div_ceil(BLOCK) * height.div_ceil(BLOCK)) as usize,
            NONE,
        );
        self.blocks.clear();
        self.copies.clear();
    }
    pub fn style(&self) -> &StrokeStyle {
        &self.style
    }

    fn block(&mut self, texel: u32, pixels: &[[f32; 4]]) -> (usize, usize) {
        let (x, y) = (texel % self.width, texel / self.width);
        let index = y / BLOCK * self.width.div_ceil(BLOCK) + x / BLOCK;
        let offset = ((y % BLOCK) * BLOCK + x % BLOCK) as usize;
        let slot = &mut self.slots[index as usize];
        if *slot == NONE {
            *slot = self.blocks.len() as u32;
            let mut before = vec![[0.0; 4]; BLOCK_TEXELS];
            let (x0, y0) = (x / BLOCK * BLOCK, y / BLOCK * BLOCK);
            let columns = BLOCK.min(self.width - x0) as usize;
            for row in 0..BLOCK.min(self.height - y0) {
                let from = ((y0 + row) * self.width + x0) as usize;
                let to = (row * BLOCK) as usize;
                before[to..to + columns].copy_from_slice(&pixels[from..from + columns]);
            }
            let lays = matches!(
                self.style.effect,
                BrushEffect::Paint | BrushEffect::Erase | BrushEffect::Clone
            );
            self.blocks.push(Block {
                index,
                before,
                laid: if lays {
                    vec![[0.0; 4]; BLOCK_TEXELS]
                } else {
                    Vec::new()
                },
                relief: Vec::new(),
            });
        }
        (*slot as usize, offset)
    }

    /// Colour of a texel before this stroke touched it.
    fn original(&self, texel: u32, pixels: &[[f32; 4]]) -> [f32; 4] {
        let (x, y) = (texel % self.width, texel / self.width);
        let index = y / BLOCK * self.width.div_ceil(BLOCK) + x / BLOCK;
        match self.slots[index as usize] {
            NONE => pixels[texel as usize],
            slot => self.blocks[slot as usize].before[((y % BLOCK) * BLOCK + x % BLOCK) as usize],
        }
    }

    /// Lay one dab. `color` is straight linear RGBA and `flow` its strength.
    /// `copy` numbers the mirrored copies of one brush. Clone dabs also need the
    /// texels under the brush at the place they copy from.
    pub fn dab(
        &mut self,
        target: &mut TiledSurface,
        texels: &[BrushTexel],
        color: [f32; 4],
        flow: f32,
        copy: usize,
        source: &[BrushTexel],
    ) {
        if texels.is_empty()
            || (target.surface().width, target.surface().height) != (self.width, self.height)
        {
            return;
        }
        if !self.met_paint {
            let pixels = target.surface().pixels();
            self.met_paint = texels.iter().any(|t| pixels[t.index as usize][3] > 0.0);
        }
        match self.style.effect {
            BrushEffect::Paint => self.lay(target, texels, flow * color[3], |_| {
                Some([color[0], color[1], color[2], 1.0])
            }),
            BrushEffect::Erase => self.lay(target, texels, flow * color[3], |_| {
                Some([0.0, 0.0, 0.0, 1.0])
            }),
            BrushEffect::Clone => {
                let mut grid = std::mem::take(&mut self.source);
                let pixels = target.surface().pixels();
                grid.gather(source, |i| self.original(i, pixels));
                self.lay(target, texels, flow, |p| grid.sample(p));
                self.source = grid;
            }
            // Without colour these tools rework height alone; see `dab_height`.
            _ if !self.style.color && self.style.height.is_some() => {}
            BrushEffect::Smudge => self.smudge(target, None, texels, flow, copy),
            BrushEffect::Blur | BrushEffect::Sharpen => self.focus(target, None, texels, flow),
            BrushEffect::Dodge | BrushEffect::Burn => {
                let burn = self.style.effect == BrushEffect::Burn;
                let strength = self.style.opacity * flow * 0.35;
                self.rework(target, None, texels, |p, t| {
                    let k = strength * t.coverage;
                    let scale = if burn { 1.0 - k } else { 1.0 + k };
                    [p[0] * scale, p[1] * scale, p[2] * scale, p[3]]
                });
            }
        }
    }

    /// The part of a dab that concerns height. `plane` is the layer's height before
    /// the stroke, empty if it has none. Height that is laid or erased follows the
    /// coverage and needs nothing here.
    pub fn dab_height(
        &mut self,
        target: &mut TiledSurface,
        plane: &[f32],
        texels: &[BrushTexel],
        flow: f32,
        copy: usize,
        source: &[BrushTexel],
    ) {
        if texels.is_empty() || !self.style.changes_height(!plane.is_empty()) {
            return;
        }
        if !self.met_paint && !plane.is_empty() {
            self.met_paint = texels.iter().any(|t| plane[t.index as usize] != 0.0);
        }
        match self.style.effect {
            BrushEffect::Smudge => self.smudge(target, Some(plane), texels, flow, copy),
            BrushEffect::Blur | BrushEffect::Sharpen => {
                self.focus(target, Some(plane), texels, flow);
            }
            BrushEffect::Clone => {
                let mut grid = std::mem::take(&mut self.source);
                grid.gather(source, |i| {
                    [plane.get(i as usize).copied().unwrap_or(0.0), 0.0, 0.0, 0.0]
                });
                let strength = self.style.opacity * flow;
                self.rework(target, Some(plane), texels, |p, t| {
                    let Some(from) = grid.sample(t.position) else {
                        return p;
                    };
                    let k = (strength * t.coverage).clamp(0.0, 1.0);
                    [p[0] + (from[0] - p[0]) * k, 0.0, 0.0, 0.0]
                });
                self.source = grid;
            }
            _ => {}
        }
    }

    /// A texel as it now is: its colour, or its height in the first value when
    /// `on` names the layer's height before the stroke.
    fn now(&self, target: &TiledSurface, on: Option<&[f32]>, texel: u32) -> [f32; 4] {
        match on {
            None => target.surface().pixels()[texel as usize],
            Some(plane) => {
                let height = self
                    .reworked_height(texel)
                    .or_else(|| plane.get(texel as usize).copied());
                [height.unwrap_or(0.0), 0.0, 0.0, 0.0]
            }
        }
    }

    /// Height of a texel in a part of the surface where the stroke reworked it.
    pub fn reworked_height(&self, texel: u32) -> Option<f32> {
        let (x, y) = (texel % self.width, texel / self.width);
        let index = y / BLOCK * self.width.div_ceil(BLOCK) + x / BLOCK;
        let slot = *self.slots.get(index as usize)?;
        let block = self.blocks.get(slot as usize)?;
        block
            .relief
            .get(((y % BLOCK) * BLOCK + x % BLOCK) as usize)
            .copied()
    }

    /// Record a reworked height, taking up its block from the layer first.
    fn set_height(&mut self, target: &TiledSurface, plane: &[f32], texel: u32, height: f32) {
        let width = self.width;
        let inside = self.height;
        let (slot, offset) = self.block(texel, target.surface().pixels());
        let block = &mut self.blocks[slot];
        if block.relief.is_empty() {
            block.relief = vec![0.0; BLOCK_TEXELS];
            if !plane.is_empty() {
                let across = width.div_ceil(BLOCK);
                let (x0, y0) = (block.index % across * BLOCK, block.index / across * BLOCK);
                let columns = BLOCK.min(width - x0) as usize;
                for row in 0..BLOCK.min(inside - y0) {
                    let from = ((y0 + row) * width + x0) as usize;
                    let to = (row * BLOCK) as usize;
                    block.relief[to..to + columns].copy_from_slice(&plane[from..from + columns]);
                }
            }
        }
        block.relief[offset] = valid_height(height);
    }

    /// Add paint to the stroke and show it over the original texels.
    fn lay(
        &mut self,
        target: &mut TiledSurface,
        texels: &[BrushTexel],
        flow: f32,
        color: impl Fn(Vec2) -> Option<[f32; 4]> + Sync,
    ) {
        let style = self.style;
        let mut marked = NONE;
        let amount = |t: &BrushTexel| (t.coverage * flow).clamp(0.0, 1.0);
        let threads = threads::for_work(texels.len(), PARALLEL_TEXELS);
        if threads == 1 {
            for t in texels {
                let amount = amount(t);
                let Some(c) = (amount > 0.0).then(|| color(t.position)).flatten() else {
                    continue;
                };
                let (block, offset) = self.block(t.index, target.surface().pixels());
                let out = self.blocks[block].add(offset, c, amount, &style);
                write(target, t.index, out, &mut marked);
            }
            return;
        }
        // Rows of blocks share no texel, so each can be painted by itself.
        struct Row<'a> {
            texels: Vec<BrushTexel>,
            blocks: Vec<Option<&'a mut Block>>,
            pixels: &'a mut [[f32; 4]],
        }
        let (width, across) = (self.width, self.width.div_ceil(BLOCK));
        let mut by_row = vec![Vec::new(); self.height.div_ceil(BLOCK) as usize];
        for t in texels.iter().filter(|t| amount(t) > 0.0) {
            self.block(t.index, target.surface().pixels());
            mark(target, t.index, &mut marked);
            by_row[(t.index / width / BLOCK) as usize].push(*t);
        }
        let pixels = target.surface_mut().pixels_mut();
        let mut rows: Vec<_> = by_row
            .into_iter()
            .zip(pixels.chunks_mut((width * BLOCK) as usize))
            .map(|(texels, pixels)| Row {
                texels,
                blocks: (0..across).map(|_| None).collect(),
                pixels,
            })
            .collect();
        for block in &mut self.blocks {
            let index = block.index;
            rows[(index / across) as usize].blocks[(index % across) as usize] = Some(block);
        }
        rows.retain(|row| !row.texels.is_empty());
        let rows: Vec<_> = rows.into_iter().map(Mutex::new).collect();
        threads::in_order(threads, rows.len(), |i| {
            let mut row = rows[i].lock().expect("each row is painted once");
            let Row {
                texels,
                blocks,
                pixels,
            } = &mut *row;
            for t in texels {
                let Some(c) = color(t.position) else {
                    continue;
                };
                let (x, y) = (t.index % width, t.index / width % BLOCK);
                if let Some(block) = &mut blocks[(x / BLOCK) as usize] {
                    let offset = (y * BLOCK + x % BLOCK) as usize;
                    let out = block.add(offset, c, amount(t), &style);
                    pixels[(y * width + x) as usize] = associated(out);
                }
            }
        });
    }

    /// Change existing texels in place.
    fn rework(
        &mut self,
        target: &mut TiledSurface,
        on: Option<&[f32]>,
        texels: &[BrushTexel],
        change: impl Fn([f32; 4], &BrushTexel) -> [f32; 4],
    ) {
        let mut marked = NONE;
        for t in texels {
            let now = self.now(target, on, t.index);
            let mut out = change(now, t);
            if let Some(plane) = on {
                if self.style.alpha_lock {
                    let paint = target.surface().pixels()[t.index as usize][3];
                    out[0] = now[0] + (out[0] - now[0]) * paint;
                }
                if out[0] != now[0] {
                    self.set_height(target, plane, t.index, out[0]);
                    mark(target, t.index, &mut marked);
                }
                continue;
            }
            if self.style.alpha_lock {
                let scale = if out[3] > 0.0 { now[3] / out[3] } else { 0.0 };
                out = [out[0] * scale, out[1] * scale, out[2] * scale, now[3]];
            }
            if out != now {
                self.block(t.index, target.surface().pixels());
                write(target, t.index, out, &mut marked);
            }
        }
    }

    /// Most places along the way between two dabs that a smudge looks at.
    const SMUDGE_STEPS: usize = 16;

    fn smudge(
        &mut self,
        target: &mut TiledSurface,
        on: Option<&[f32]>,
        texels: &[BrushTexel],
        flow: f32,
        copy: usize,
    ) {
        let copy = copy * 2 + usize::from(on.is_some());
        if self.copies.len() <= copy {
            self.copies.resize_with(copy + 1, Carried::default);
        }
        let mut carried = std::mem::take(&mut self.copies[copy]);
        if !carried.paint.is_empty() {
            let strength = self.style.opacity * flow;
            let moved = carried.moved(texels);
            // The brush drags paint all the way between two dabs. Dropping it at
            // the dabs alone would leave a row of copies of any thin detail.
            let cells = moved.length() * carried.paint.size as f32 * 0.5;
            let steps = (cells.ceil() as usize).clamp(1, Self::SMUDGE_STEPS);
            self.rework(target, on, texels, |p, t| {
                let (mut sum, mut count) = ([0.0; 4], 0.0);
                for step in 0..steps {
                    let part = (step as f32 + 0.5) / steps as f32 - 0.5;
                    if let Some(c) = carried.paint.sample(t.position + moved * part) {
                        count += 1.0;
                        for i in 0..4 {
                            sum[i] += c[i];
                        }
                    }
                }
                if count == 0.0 {
                    return p;
                }
                let k = strength * t.coverage;
                std::array::from_fn(|i| p[i] + (sum[i] / count - p[i]) * k)
            });
        }
        carried.paint.gather(texels, |i| self.now(target, on, i));
        carried.remember(texels);
        self.copies[copy] = carried;
    }

    /// Blur and sharpen by the difference from a smoothed copy, which keeps
    /// detail finer than the brush grid.
    fn focus(
        &mut self,
        target: &mut TiledSurface,
        on: Option<&[f32]>,
        texels: &[BrushTexel],
        flow: f32,
    ) {
        let mut sharp = std::mem::take(&mut self.source);
        let mut soft = std::mem::take(&mut self.blurred);
        sharp.gather(texels, |i| self.now(target, on, i));
        soft.clone_from(&sharp);
        soft.blur();
        let strength = self.style.opacity * flow;
        let sharpen = self.style.effect == BrushEffect::Sharpen;
        self.rework(target, on, texels, |p, t| {
            let (Some(a), Some(b)) = (sharp.sample(t.position), soft.sample(t.position)) else {
                return p;
            };
            let k = strength * t.coverage;
            if sharpen {
                std::array::from_fn(|i| p[i] + (a[i] - b[i]) * k)
            } else {
                // Texel detail fades with the rest of the difference.
                std::array::from_fn(|i| p[i] + (b[i] - a[i] + (a[i] - p[i]) * 0.5) * k)
            }
        });
        self.source = sharp;
        self.blurred = soft;
    }

    /// How far the stroke covers a texel so far.
    pub fn coverage(&self, texel: u32) -> f32 {
        let (x, y) = (texel % self.width, texel / self.width);
        let index = y / BLOCK * self.width.div_ceil(BLOCK) + x / BLOCK;
        match self.slots.get(index as usize) {
            None | Some(&NONE) => 0.0,
            Some(&slot) => self.blocks[slot as usize]
                .laid
                .get(((y % BLOCK) * BLOCK + x % BLOCK) as usize)
                .map_or(0.0, |p| p[3] * self.style.opacity),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
    /// The brush can only change paint that is there, and found none.
    pub fn found_nothing(&self) -> bool {
        self.style.effect.needs_paint() && !self.met_paint
    }
    /// Memory held for undoing and capping this stroke.
    pub fn bytes(&self) -> usize {
        self.blocks
            .iter()
            .map(|b| (b.before.len() + b.laid.len()) * 16 + b.relief.len() * 4)
            .sum()
    }

    /// End the stroke, handing over every rectangle it may have changed.
    pub fn finish(&mut self) -> Vec<ChangedBlock> {
        let across = self.width.div_ceil(BLOCK).max(1);
        self.slots.clear();
        self.copies.clear();
        self.met_paint = false;
        let mut blocks = std::mem::take(&mut self.blocks);
        blocks.sort_unstable_by_key(|b| b.index);
        blocks
            .into_iter()
            .map(|b| {
                let (x, y) = (b.index % across * BLOCK, b.index / across * BLOCK);
                let (width, height) = (BLOCK.min(self.width - x), BLOCK.min(self.height - y));
                let before = cropped(&b.before, width, height, |p| p);
                let relief = cropped(&b.relief, width, height, |h| h);
                let opacity = self.style.opacity;
                let coverage = if b.laid.is_empty() {
                    Vec::new()
                } else {
                    cropped(&b.laid, width, height, |p| p[3] * opacity)
                };
                ChangedBlock {
                    x,
                    y,
                    width,
                    height,
                    before,
                    coverage,
                    relief,
                }
            })
            .collect()
    }

    /// Put back every texel as it was before the stroke.
    pub fn cancel(&mut self, target: &mut TiledSurface) {
        for block in self.finish() {
            block.restore(target);
        }
    }
}

/// The part of a block that lies inside the image.
fn cropped<S: Copy, T>(block: &[S], width: u32, height: u32, value: impl Fn(S) -> T) -> Vec<T> {
    let rows = block.chunks_exact(BLOCK as usize).take(height as usize);
    rows.flat_map(|row| row[..width as usize].iter().map(|p| value(*p)))
        .collect()
}

impl ChangedBlock {
    /// The blocks in which two whole images differ, holding the first one's texels.
    pub fn between(before: &[[f32; 4]], after: &[[f32; 4]], width: u32, height: u32) -> Vec<Self> {
        let mut out = Vec::new();
        for y in (0..height).step_by(BLOCK as usize) {
            for x in (0..width).step_by(BLOCK as usize) {
                let (w, h) = (BLOCK.min(width - x), BLOCK.min(height - y));
                let rows = || {
                    (y..y + h).map(move |row| {
                        let start = (row * width + x) as usize;
                        start..start + w as usize
                    })
                };
                if rows().any(|r| !same_bits(&before[r.clone()], &after[r])) {
                    out.push(Self {
                        x,
                        y,
                        width: w,
                        height: h,
                        before: rows().flat_map(|r| before[r].iter().copied()).collect(),
                        coverage: Vec::new(),
                        relief: Vec::new(),
                    });
                }
            }
        }
        out
    }

    pub fn restore(&self, target: &mut TiledSurface) {
        let across = target.surface().width as usize;
        for (row, from) in self.before.chunks_exact(self.width as usize).enumerate() {
            let to = (self.y as usize + row) * across + self.x as usize;
            target.surface_mut().pixels_mut()[to..to + from.len()].copy_from_slice(from);
        }
        target.mark_region_dirty(self.x, self.y, self.width, self.height);
    }
}

fn same_bits(a: &[[f32; 4]], b: &[[f32; 4]]) -> bool {
    bytemuck::cast_slice::<_, u8>(a) == bytemuck::cast_slice::<_, u8>(b)
}

/// An associated colour kept one: roundoff must not leave the range.
fn associated(color: [f32; 4]) -> [f32; 4] {
    let alpha = color[3].clamp(0.0, 1.0);
    [
        color[0].clamp(0.0, alpha),
        color[1].clamp(0.0, alpha),
        color[2].clamp(0.0, alpha),
        alpha,
    ]
}

fn write(target: &mut TiledSurface, texel: u32, color: [f32; 4], marked: &mut u32) {
    target.surface_mut().pixels_mut()[texel as usize] = associated(color);
    mark(target, texel, marked);
}

/// Flag the texel's tile as changed. `marked` remembers the last tile flagged,
/// since neighbours share theirs.
fn mark(target: &mut TiledSurface, texel: u32, marked: &mut u32) {
    let width = target.surface().width;
    let (x, y, size) = (texel % width, texel / width, target.tile_size());
    let tile = y / size * width.div_ceil(size) + x / size;
    if *marked != tile {
        *marked = tile;
        target.mark_dirty(x, y);
    }
}

/// Paint a smudging brush took up at its last dab.
#[derive(Clone, Default)]
struct Carried {
    paint: BrushGrid,
    /// Where some of the texels lay on the brush, in the order of their index.
    places: Vec<(u32, Vec2)>,
}

impl Carried {
    /// Texels remembered: a fixed choice of indices, so that two overlapping
    /// dabs remember the same ones.
    fn marks(texels: &[BrushTexel]) -> impl Iterator<Item = &BrushTexel> {
        let one_in = (texels.len() / 256).max(1).next_power_of_two() as u32;
        texels
            .iter()
            .filter(move |t| (t.index.wrapping_mul(0x9E37_79B1) >> 16).is_multiple_of(one_in))
    }

    fn remember(&mut self, texels: &[BrushTexel]) {
        self.places.clear();
        self.places
            .extend(Self::marks(texels).map(|t| (t.index, t.position)));
        self.places.sort_unstable_by_key(|(index, _)| *index);
    }

    /// How far the brush went since, in radii and along its own axes.
    fn moved(&self, texels: &[BrushTexel]) -> Vec2 {
        let (mut sum, mut count) = (Vec2::ZERO, 0.0);
        for t in Self::marks(texels) {
            if let Ok(at) = self.places.binary_search_by_key(&t.index, |(i, _)| *i) {
                sum += self.places[at].1 - t.position;
                count += 1.0;
            }
        }
        if count > 0.0 { sum / count } else { Vec2::ZERO }
    }
}

/// Colours laid out on the brush itself, spanning -1 to 1 both ways.
#[derive(Clone, Default)]
struct BrushGrid {
    size: usize,
    color: Vec<[f32; 4]>,
    weight: Vec<f32>,
}

impl BrushGrid {
    const LARGEST: usize = 256;

    fn is_empty(&self) -> bool {
        self.size == 0
    }

    fn gather(&mut self, texels: &[BrushTexel], color: impl Fn(u32) -> [f32; 4]) {
        // About one cell for each texel, so neither detail nor gaps appear.
        self.size = ((texels.len() as f32 * 1.27).sqrt() as usize).clamp(6, Self::LARGEST);
        let cells = self.size * self.size;
        self.color.clear();
        self.color.resize(cells, [0.0; 4]);
        self.weight.clear();
        self.weight.resize(cells, 0.0);
        let mut any = false;
        for t in texels {
            let Some((x, y, fx, fy)) = self.place(t.position) else {
                continue;
            };
            any = true;
            let c = color(t.index);
            for (dx, dy, w) in corners(fx, fy) {
                let cell = (y + dy) * self.size + x + dx;
                self.weight[cell] += w;
                for i in 0..4 {
                    self.color[cell][i] += c[i] * w;
                }
            }
        }
        if !any {
            self.size = 0;
            return;
        }
        for (c, w) in self.color.iter_mut().zip(&mut self.weight) {
            if *w > 1.0e-3 {
                *c = c.map(|v| v / *w);
                *w = 1.0;
            } else {
                *w = 0.0;
            }
        }
        // Close single-cell gaps between sparse texels.
        for _ in 0..2 {
            self.grow();
        }
    }

    fn grow(&mut self) {
        let n = self.size;
        let mut filled = Vec::new();
        for y in 0..n {
            for x in 0..n {
                if self.weight[y * n + x] > 0.0 {
                    continue;
                }
                let (mut sum, mut count) = ([0.0; 4], 0.0);
                for (nx, ny) in [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ] {
                    if nx < n && ny < n && self.weight[ny * n + nx] > 0.0 {
                        count += 1.0;
                        for i in 0..4 {
                            sum[i] += self.color[ny * n + nx][i];
                        }
                    }
                }
                if count > 0.0 {
                    filled.push((y * n + x, sum.map(|v| v / count)));
                }
            }
        }
        for (cell, color) in filled {
            self.color[cell] = color;
            self.weight[cell] = 1.0;
        }
    }

    fn place(&self, p: Vec2) -> Option<(usize, usize, f32, f32)> {
        if !(p.abs().max_element() <= 1.05) || self.size < 2 {
            return None;
        }
        let last = (self.size - 1) as f32;
        let at = (p.clamp(Vec2::NEG_ONE, Vec2::ONE) * 0.5 + 0.5) * last;
        let cell = at.floor().min(Vec2::splat(last - 1.0));
        let f = at - cell;
        Some((cell.x as usize, cell.y as usize, f.x, f.y))
    }

    fn sample(&self, p: Vec2) -> Option<[f32; 4]> {
        let (x, y, fx, fy) = self.place(p)?;
        let (mut sum, mut weight) = ([0.0; 4], 0.0);
        for (dx, dy, w) in corners(fx, fy) {
            let cell = (y + dy) * self.size + x + dx;
            let w = w * self.weight[cell];
            weight += w;
            for i in 0..4 {
                sum[i] += self.color[cell][i] * w;
            }
        }
        (weight > 1.0e-3).then(|| sum.map(|v| v / weight))
    }

    /// Three box passes, close to a Gaussian an eighth of the brush wide.
    fn blur(&mut self) {
        let n = self.size;
        let reach = (n / 16).max(1);
        let mut line = vec![([0.0f32; 4], 0.0f32); n];
        for pass in 0..6 {
            let (step, stride) = if pass % 2 == 0 { (1, n) } else { (n, 1) };
            for row in 0..n {
                let cell = |i: usize| row * stride + i * step;
                let (mut sum, mut weight) = ([0.0f32; 4], 0.0f32);
                let add = |sum: &mut [f32; 4], weight: &mut f32, i: usize, sign: f32| {
                    let w = self.weight[cell(i)] * sign;
                    *weight += w;
                    for c in 0..4 {
                        sum[c] += self.color[cell(i)][c] * w;
                    }
                };
                for i in 0..reach.min(n) {
                    add(&mut sum, &mut weight, i, 1.0);
                }
                for (i, out) in line.iter_mut().enumerate() {
                    if i + reach < n {
                        add(&mut sum, &mut weight, i + reach, 1.0);
                    }
                    if i > reach {
                        add(&mut sum, &mut weight, i - reach - 1, -1.0);
                    }
                    *out = (sum, weight);
                }
                for (i, (sum, weight)) in line.iter().enumerate() {
                    if self.weight[cell(i)] > 0.0 && *weight > 0.5 {
                        self.color[cell(i)] = sum.map(|v| (v / weight).clamp(0.0, 1.0));
                    }
                }
            }
        }
    }
}

fn corners(fx: f32, fy: f32) -> [(usize, usize, f32); 4] {
    [
        (0, 0, (1.0 - fx) * (1.0 - fy)),
        (1, 0, fx * (1.0 - fy)),
        (0, 1, (1.0 - fx) * fy),
        (1, 1, fx * fy),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: u32 = 80;

    fn disc(x: f32, y: f32, radius: f32) -> Vec<BrushTexel> {
        let mut out = Vec::new();
        for py in 0..SIZE {
            for px in 0..SIZE {
                let p = (Vec2::new(px as f32 + 0.5, py as f32 + 0.5) - Vec2::new(x, y)) / radius;
                if p.length() <= 1.0 {
                    out.push(BrushTexel {
                        index: py * SIZE + px,
                        coverage: 1.0,
                        position: p,
                    });
                }
            }
        }
        out
    }
    fn surface(color: impl Fn(u32, u32) -> [f32; 4]) -> TiledSurface {
        let mut out = TiledSurface::new(SIZE, SIZE, 32);
        for y in 0..SIZE {
            for x in 0..SIZE {
                out.surface_mut().set_pixel(x, y, color(x, y));
            }
        }
        out
    }
    fn stroke(effect: BrushEffect, opacity: f32) -> StrokePaint {
        let mut paint = StrokePaint::default();
        let style = StrokeStyle {
            effect,
            opacity,
            ..Default::default()
        };
        paint.begin(style, SIZE, SIZE);
        paint
    }
    fn at(target: &TiledSurface, x: u32, y: u32) -> [f32; 4] {
        target.surface().get_pixel(x, y).unwrap()
    }
    fn valid(target: &TiledSurface) -> bool {
        crate::uv_layers::valid_uv_pixels(target.surface().pixels(), (SIZE * SIZE) as usize)
    }

    #[test]
    fn a_dab_laid_by_many_threads_equals_one_laid_in_parts() {
        const WIDE: u32 = 300;
        let texels: Vec<_> = (0..WIDE * WIDE)
            .map(|index| BrushTexel {
                index,
                coverage: (index % 7) as f32 / 6.0,
                position: Vec2::ZERO,
            })
            .collect();
        assert!(texels.len() > PARALLEL_TEXELS);
        for effect in [BrushEffect::Paint, BrushEffect::Erase] {
            let paint = |share: usize| {
                let mut target = TiledSurface::new(WIDE, WIDE, 64);
                target.surface_mut().pixels_mut().fill([0.1, 0.3, 0.2, 0.6]);
                let mut paint = StrokePaint::default();
                let style = StrokeStyle {
                    effect,
                    opacity: 0.8,
                    ..Default::default()
                };
                paint.begin(style, WIDE, WIDE);
                for part in texels.chunks(share).chain(texels.chunks(share)) {
                    paint.dab(&mut target, part, [0.9, 0.2, 0.4, 1.0], 0.5, 0, &[]);
                }
                target
            };
            let (whole, parts) = (paint(texels.len()), paint(1_000));
            assert!(whole.surface().pixels() == parts.surface().pixels());
        }
    }

    #[test]
    fn opacity_caps_the_stroke_while_flow_builds_up_to_it() {
        let mut target = surface(|_, _| [0.0; 4]);
        let mut paint = stroke(BrushEffect::Paint, 0.5);
        let texels = disc(40.0, 40.0, 10.0);
        let mut last = 0.0;
        for i in 0..40 {
            paint.dab(&mut target, &texels, [1.0, 0.0, 0.0, 1.0], 0.2, 0, &[]);
            let alpha = at(&target, 40, 40)[3];
            assert!(alpha >= last && alpha <= 0.5, "dab {i}: {alpha}");
            last = alpha;
        }
        assert!(last > 0.499);
        assert!(valid(&target));
        // A second stroke starts its own allowance.
        paint.finish();
        paint.begin(*paint.style(), SIZE, SIZE);
        let style = *paint.style();
        paint.begin(style, SIZE, SIZE);
        paint.dab(&mut target, &texels, [1.0, 0.0, 0.0, 1.0], 1.0, 0, &[]);
        assert!((at(&target, 40, 40)[3] - 0.75).abs() < 1e-3);
    }

    #[test]
    fn erasing_and_alpha_lock_respect_existing_paint() {
        let start = |x: u32, _| {
            if x < 40 {
                [0.2, 0.4, 0.1, 0.5]
            } else {
                [0.0; 4]
            }
        };
        let texels = disc(40.0, 40.0, 20.0);
        let mut target = surface(start);
        stroke(BrushEffect::Erase, 0.5).dab(&mut target, &texels, [1.0; 4], 1.0, 0, &[]);
        assert_eq!(at(&target, 30, 40), [0.1, 0.2, 0.05, 0.25]);

        let mut target = surface(start);
        let mut paint = StrokePaint::default();
        paint.begin(
            StrokeStyle {
                alpha_lock: true,
                ..Default::default()
            },
            SIZE,
            SIZE,
        );
        paint.dab(&mut target, &texels, [1.0, 0.0, 0.0, 1.0], 1.0, 0, &[]);
        assert_eq!(at(&target, 30, 40), [0.5, 0.0, 0.0, 0.5]);
        assert_eq!(at(&target, 50, 40), [0.0; 4]);
    }

    #[test]
    fn cancel_restores_every_bit_and_finish_reports_only_touched_blocks() {
        let start = |x: u32, y: u32| [0.001 * x as f32, 0.002 * y as f32, 0.0, 1.0];
        let mut target = surface(start);
        let original = target.surface().pixels().to_vec();
        for effect in [
            BrushEffect::Paint,
            BrushEffect::Erase,
            BrushEffect::Smudge,
            BrushEffect::Blur,
            BrushEffect::Sharpen,
            BrushEffect::Dodge,
            BrushEffect::Burn,
        ] {
            let mut paint = stroke(effect, 1.0);
            for i in 0..5 {
                let texels = disc(62.0 + i as f32 * 3.0, 70.0, 9.0);
                paint.dab(&mut target, &texels, [0.9, 0.8, 0.1, 1.0], 0.7, 0, &[]);
            }
            assert!(valid(&target), "{effect:?}");
            assert_ne!(target.surface().pixels(), original, "{effect:?}");
            assert!(paint.bytes() < original.len() * 32);
            paint.cancel(&mut target);
            assert_eq!(target.surface().pixels(), original, "{effect:?}");
        }
    }

    #[test]
    fn smudge_drags_colour_along_the_stroke() {
        let mut target = surface(|x, _| {
            if x < 40 {
                [1.0, 0.0, 0.0, 1.0]
            } else {
                [0.0, 0.0, 1.0, 1.0]
            }
        });
        let mut paint = stroke(BrushEffect::Smudge, 1.0);
        for i in 0..20 {
            let texels = disc(30.0 + i as f32, 40.0, 10.0);
            paint.dab(&mut target, &texels, [0.0; 4], 0.9, 0, &[]);
        }
        assert!(at(&target, 45, 40)[0] > 0.3, "{:?}", at(&target, 45, 40));
        assert_eq!(at(&target, 45, 10), [0.0, 0.0, 1.0, 1.0]);
        assert!(valid(&target));
    }

    #[test]
    fn smudge_leaves_no_row_of_copies_of_a_thin_line() {
        let mut target = surface(|x, _| {
            let v = if (30..33).contains(&x) { 1.0 } else { 0.0 };
            [v, v, v, 1.0]
        });
        let mut paint = stroke(BrushEffect::Smudge, 1.0);
        // Steps of twice the width of the line.
        for i in 0..8 {
            let texels = disc(24.0 + i as f32 * 6.0, 40.0, 24.0);
            paint.dab(&mut target, &texels, [0.0; 4], 0.8, 0, &[]);
        }
        // The line spreads into one hump. Every further rise is another copy.
        let trail: Vec<f32> = (34..SIZE).map(|x| at(&target, x, 40)[0]).collect();
        let peak = trail.iter().copied().fold(0.0, f32::max);
        assert!(peak > 0.05, "nothing was dragged: {trail:?}");
        let rises: f32 = trail.windows(2).map(|w| (w[1] - w[0]).max(0.0)).sum();
        assert!(rises - peak < 0.02, "copies of the line: {trail:?}");
    }

    #[test]
    fn blur_softens_and_sharpen_steepens_an_edge() {
        let ramp = |x: u32, _| {
            let v = ((x as f32 - 30.0) / 20.0).clamp(0.2, 0.8);
            [v, v, v, 1.0]
        };
        // Just beside the ends of the ramp, where sharpening overshoots.
        let contrast = |t: &TiledSurface| at(t, 47, 40)[0] - at(t, 33, 40)[0];
        let steps = |x: u32, _| {
            if x < 40 {
                [0.2, 0.2, 0.2, 1.0]
            } else {
                [0.8, 0.8, 0.8, 1.0]
            }
        };
        let texels = disc(40.0, 40.0, 24.0);
        let mut target = surface(steps);
        let mut paint = stroke(BrushEffect::Blur, 1.0);
        for _ in 0..6 {
            paint.dab(&mut target, &texels, [0.0; 4], 1.0, 0, &[]);
        }
        let edge = at(&target, 40, 40)[0] - at(&target, 39, 40)[0];
        assert!(edge < 0.2, "edge still {edge}");
        assert!(at(&target, 36, 40)[0] > 0.25 && at(&target, 43, 40)[0] < 0.75);

        let mut target = surface(ramp);
        let before = contrast(&target);
        let mut paint = stroke(BrushEffect::Sharpen, 1.0);
        for _ in 0..4 {
            paint.dab(&mut target, &texels, [0.0; 4], 1.0, 0, &[]);
        }
        assert!(contrast(&target) > before + 0.02);
        assert!(valid(&target));
    }

    #[test]
    fn clone_copies_the_original_even_after_painting_over_it() {
        let pattern = |x: u32, y: u32| [(x % 16) as f32 / 16.0, (y % 16) as f32 / 16.0, 0.0, 1.0];
        let mut target = surface(|x, y| if x < 40 { pattern(x, y) } else { [0.0; 4] });
        let mut paint = stroke(BrushEffect::Clone, 1.0);
        for _ in 0..3 {
            paint.dab(
                &mut target,
                &disc(60.0, 40.0, 9.0),
                [0.0; 4],
                1.0,
                0,
                &disc(20.0, 40.0, 9.0),
            );
        }
        for (x, y) in [(60, 40), (57, 44), (63, 38)] {
            let (out, from) = (at(&target, x, y), pattern(x - 40, y));
            for c in 0..4 {
                assert!((out[c] - from[c]).abs() < 0.06, "{out:?} {from:?}");
            }
        }
    }
}
