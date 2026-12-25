//! Painted height on the surface that is being sculpted.
//!
//! The height belongs to the texture, so strokes, dynamic detail and levels carry it
//! along without any work: they keep the texture coordinates. It is read again only
//! when the paint or its layout changes. The material shows it as light and shade, and
//! for an object that is displaced by its height the chunks move as well.

use super::shading::{HeightUniform, ShownRelief};
use super::{SculptState, SculptingData};
use crate::mesh_paint_mode::PaintableMesh;
use crate::mesh_painting_system::{MeshPaintTexture, MeshPaintingResource};
use crate::painted_height::{Displaced, PaintedHeight};
use crate::painted_relief::PaintedRelief;
use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use painting::HeightMap;
use painting::Slopes;
use pentimento_ipc::PaintedHeightView;
use sculpting::{ChunkedMesh, Displacement};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Texels that are worked out while the editor waits.
const QUICK: usize = 1 << 18;

/// Slopes as a texture, for a steepest one of 1.
struct Picture {
    pixels: Vec<u8>,
    steepest: f32,
}

/// The height of one layout.
struct Field {
    layout: u32,
    map: Arc<HeightMap>,
    slopes: Option<(Handle<Image>, f32)>,
}

/// What a background thread found out.
enum Found {
    Borders(u32, Option<Arc<Slopes>>),
    Picture(u32, Picture),
}

/// The height map that moves a surface, and by how much of it.
pub(crate) type Moving = (Arc<HeightMap>, f32);

/// What moves the surface that an object shows now, if that was worked out already.
pub(super) fn moving(world: &World, object: Entity) -> Option<Moving> {
    if !world.resource::<SculptState>().painted_height {
        return None;
    }
    let settings = world.get::<PaintedHeight>(object)?.0;
    let displaced = world.get::<Displaced>(object)?;
    let map = displaced.map().filter(|_| displaced.is_shown())?;
    (settings.view == PaintedHeightView::Displaced).then(|| (map.clone(), settings.amount))
}

/// Painted height of the current session.
#[derive(Default)]
pub(crate) struct SculptHeight {
    /// Where the charts of each layout of this session end, also for undoing.
    borders: HashMap<u32, Arc<Slopes>>,
    /// Layouts whose borders cannot be found.
    without: Vec<u32>,
    field: Option<Field>,
    working: Option<Mutex<Receiver<Found>>>,
    /// The paint changed while the picture in progress was made.
    late: bool,
    /// What moves the surface at present: height map and amount.
    moving: Option<Moving>,
    /// Counts the changes of the paint.
    repaints: u64,
}

impl SculptHeight {
    /// `moving` is what moves the first shown surface, with this layout.
    pub fn starting_with(layout: u32, moving: Option<Moving>) -> Self {
        let field = moving.as_ref().map(|(map, _)| Field {
            layout,
            map: map.clone(),
            slopes: None,
        });
        Self {
            field,
            moving,
            ..default()
        }
    }
    /// The height of the shown layout, if something shows it.
    pub fn map(&self) -> Option<&Arc<HeightMap>> {
        self.field.as_ref().map(|field| &field.map)
    }
    pub fn repaints(&self) -> u64 {
        self.repaints
    }
    pub fn borders(&mut self, layout: u32, slopes: Arc<Slopes>) {
        self.borders.insert(layout, slopes);
    }
    /// A layout has the charts of another one.
    pub fn same_borders(&mut self, from: u32, layout: u32) {
        if let Some(slopes) = self.borders.get(&from) {
            self.borders.insert(layout, slopes.clone());
        }
    }
    /// Height map and amount by which the shown surface is moved, if it is.
    pub fn moving(&self) -> Option<&(Arc<HeightMap>, f32)> {
        self.moving.as_ref()
    }
    /// Whether something is still being worked out.
    #[cfg(test)]
    pub fn is_working(&self) -> bool {
        self.working.is_some()
    }

    fn work(&mut self, texels: usize, work: impl FnOnce() -> Found + Send + 'static) {
        let (sender, receiver) = channel();
        let work = move || {
            // Without a receiver sculpting ended.
            let _ = sender.send(work());
        };
        if texels <= QUICK {
            work();
        } else {
            let thread = std::thread::Builder::new().name("sculpt height".into());
            if let Err(error) = thread.spawn(work) {
                warn!("Cannot show painted height: {error}");
            }
        }
        self.working = Some(Mutex::new(receiver));
    }

    /// `images` is only touched when there is a new one. Otherwise the paint would be
    /// compared with what is shown in every frame.
    fn receive(&mut self, images: &mut ResMut<Assets<Image>>) {
        let Some(working) = &self.working else {
            return;
        };
        let received = working.lock().unwrap_or_else(|e| e.into_inner()).try_recv();
        if matches!(received, Err(TryRecvError::Empty)) {
            return;
        }
        self.working = None;
        match received {
            Ok(Found::Borders(layout, Some(slopes))) => self.borders(layout, slopes),
            Ok(Found::Borders(layout, None)) => self.without.push(layout),
            Ok(Found::Picture(layout, picture)) => {
                // Paint that changed since is read again.
                let field = self.field.as_mut().filter(|_| !self.late);
                if let Some(field) = field.filter(|field| field.layout == layout) {
                    let steepest = picture.steepest;
                    let image = image(field.map.size(), picture.pixels);
                    field.slopes = Some((images.add(image), steepest));
                }
            }
            Err(_) => warn!("Painted height could not be prepared for sculpting"),
        }
        self.late = false;
    }
}

fn image((width, height): (u32, u32), pixels: Vec<u8>) -> Image {
    let mut image = Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rg16Float,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        ..ImageSamplerDescriptor::linear()
    });
    image
}

/// Slopes as half floats. Dividing by the steepest keeps their precision, whatever the
/// size of the object.
fn picture(map: &HeightMap, slopes: &Slopes) -> Picture {
    let (values, steepest) = map.slopes(slopes);
    let scale = if steepest > 0.0 { 1.0 / steepest } else { 0.0 };
    let pixels = values.as_flattened().iter();
    let pixels = pixels.flat_map(|v| half(v * scale).to_le_bytes());
    Picture {
        pixels: pixels.collect(),
        steepest,
    }
}

/// A number from -1 to 1 as a float of 16 bits.
fn half(value: f32) -> u16 {
    // Moves the exponent to where the short format has it. Small numbers lose bits in
    // the same way there.
    let bits = (value.abs() * f32::from_bits((127 - 112) << 23)).to_bits();
    let sign = if value.is_sign_negative() { 0x8000 } else { 0 };
    sign | ((bits + 0x1000) >> 13) as u16
}

type Object<'a> = (
    &'a PaintableMesh,
    Option<&'a MeshPaintTexture>,
    Option<&'a PaintedRelief>,
    Option<&'a PaintedHeight>,
);

/// Bring what is shown of the painted height in line with paint, layout and settings.
pub(super) fn prepare(
    state: Res<SculptState>,
    mut data: ResMut<SculptingData>,
    painting: Option<Res<MeshPaintingResource>>,
    images: Option<ResMut<Assets<Image>>>,
    objects: Query<Object>,
) {
    let Some(target) = state.target_entity.filter(|_| state.active) else {
        return;
    };
    let (Some(painting), Some(mut images)) = (painting, images) else {
        return;
    };
    // Without a change nothing below writes, so change detection stays quiet.
    let data = data.bypass_change_detection();
    let Some(mesh) = &data.chunked_mesh else {
        return;
    };
    let layout = mesh.uv_layout;
    let height = &mut data.height;
    height.receive(&mut images);
    let paint = objects.get(target).ok().and_then(|object| {
        let id = object.0.mesh_id;
        Some((
            object,
            painting.uv_layers(id)?,
            painting.get_uv_surface(id)?,
        ))
    });
    let repainted = paint
        .as_ref()
        .is_some_and(|((_, texture, ..), _, surface)| {
            texture.is_some_and(|t| t.needs_full_upload) || surface.has_dirty_tiles()
        });
    height.repaints += u64::from(repainted);
    let settings = paint.as_ref().and_then(|(object, ..)| object.3.copied());
    let settings = settings.unwrap_or_default().0;
    let paint = paint.filter(|_| {
        state.painted_height
            && settings.view != PaintedHeightView::Hidden
            // Paint that could not follow the surface belongs somewhere else.
            && data.layouts.shown() == layout
    });
    let paint = paint.filter(|(_, layers, _)| layers.document().has_height());
    let Some(((_, _, relief, _), layers, surface)) = paint else {
        if data.displacement.is_some() || data.relief != ShownRelief::default() {
            data.displacement = None;
            data.relief = ShownRelief::default();
            height.moving = None;
        }
        // The next look at it reads the paint again.
        height.field = None;
        return;
    };
    let document = layers.document();
    let size = (document.width, document.height);
    if let Some(known) = relief
        .filter(|relief| relief.bound && height.borders.is_empty())
        .map(|relief| relief.relief.slopes())
        .filter(|slopes| slopes.size() == size)
    {
        // Sculpting began with the surface that was painted.
        height.borders(layout, known.clone());
    }
    let known = height.field.as_ref();
    if repainted || known.is_none_or(|f| f.layout != layout || f.map.size() != size) {
        height.late = height.working.is_some();
        let pixels = surface.atlas.surface().pixels();
        let map = HeightMap::of(document, Some(pixels), painting.stroke_on(surface.mesh_id));
        height.field = Some(Field {
            layout,
            map: Arc::new(map),
            slopes: None,
        });
    }
    let field = height.field.as_ref().expect("just read");
    if field.slopes.is_none() && height.working.is_none() {
        let texels = size.0 as usize * size.1 as usize;
        let borders = height.borders.get(&layout).cloned();
        match borders.filter(|slopes| slopes.size() == size) {
            Some(slopes) => {
                let map = field.map.clone();
                height.work(texels, move || {
                    Found::Picture(layout, picture(&map, &slopes))
                });
            }
            None if height.without.contains(&layout) => {}
            None => {
                let mesh = mesh.clone();
                let work = move || Found::Borders(layout, borders_of(&mesh, size));
                height.work(texels, work);
            }
        }
        height.receive(&mut images);
        if height.field.as_ref().is_some_and(|f| f.slopes.is_none()) {
            // Quick work may have found the borders only.
            let slopes = height.borders.get(&layout).cloned();
            let map = height.field.as_ref().map(|field| field.map.clone());
            if let (Some(slopes), Some(map), None) = (slopes, map, &height.working) {
                height.work(texels, move || {
                    Found::Picture(layout, picture(&map, &slopes))
                });
                height.receive(&mut images);
            }
        }
    }
    let field = height.field.as_ref().expect("just read");
    let moving = (settings.view == PaintedHeightView::Displaced)
        .then(|| (field.map.clone(), settings.amount));
    let same = match (&moving, &height.moving) {
        (Some((map, amount)), Some((other, before))) => Arc::ptr_eq(map, other) && amount == before,
        (None, None) => true,
        _ => false,
    };
    if !same {
        data.displacement = moving
            .clone()
            .map(|(map, amount)| Arc::new(Displacement::new(map, amount)));
        height.moving = moving;
    }
    let relief = match &field.slopes {
        Some((image, steepest)) => {
            let whole = Vec2::new(size.0 as f32, size.1 as f32);
            ShownRelief {
                uniform: HeightUniform {
                    world_from_local: data.model_matrix.unwrap_or_default(),
                    strength: whole * *steepest * settings.amount,
                },
                slopes: Some(image.clone()),
            }
        }
        None => ShownRelief::default(),
    };
    if data.relief != relief {
        data.relief = relief;
    }
}

/// Where the charts of a surface end that nothing was known about.
fn borders_of(mesh: &ChunkedMesh, size: (u32, u32)) -> Option<Arc<Slopes>> {
    let started = Instant::now();
    let surface = super::layout::painted(mesh.surface())?;
    let atlas = painting::surface_brush::SurfaceAtlas::new(Arc::new(surface), size.0, size.1)?;
    let slopes = painting::relief::slopes_of(&atlas);
    info!(
        "Texture borders of the sculpted surface: faces={}, elapsed_ms={}",
        mesh.total_face_count(),
        started.elapsed().as_millis()
    );
    Some(Arc::new(slopes))
}
