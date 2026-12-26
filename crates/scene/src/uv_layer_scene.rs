//! One shared UV appearance owner. Legacy projection never binds layered receivers.
//! Canvas Apply and DirectUV edit the same selected linear associated source.
use crate::{MeshPaintTexture, MeshPaintingResource, PaintMode, PaintableMesh};
use bevy::prelude::*;
use painting::uv_layers::{
    UV_COMPOSITOR, UvBlendMode, UvLayerDocument, UvLayerMeta, UvLayerOp, UvLayers,
    UvLayersDocument, UvPaintTarget,
};
use pentimento_ipc::{
    PaintCommand, UvLayerCommand as Command, UvLayerInfo, UvLayerPaintTarget as WireTarget,
    UvLayerState, UvReceiverInfo,
};
use rayon::prelude::*;

#[cfg(test)]
pub(crate) fn composite_display(
    document: &UvLayersDocument,
    color: [f32; 4],
    original: Option<&[u8]>,
) -> Vec<u8> {
    shown_pixels(&document.composite(), document.width, color, original)
}

/// The same as [`display_pixels`] by all threads.
fn shown_pixels(
    pixels: &[[f32; 4]],
    width: u32,
    color: [f32; 4],
    original: Option<&[u8]>,
) -> Vec<u8> {
    const ROWS: usize = 64;
    let share = width as usize * ROWS;
    let mut bytes = vec![0; pixels.len() * 4];
    let bands = bytes
        .par_chunks_mut(share * 4)
        .zip(pixels.par_chunks(share));
    bands.enumerate().for_each(|(i, (out, pixels))| {
        let region = (
            0,
            (i * ROWS) as u32,
            width,
            (pixels.len() / width as usize) as u32,
        );
        display_into(pixels, color, original, width, region, out);
    });
    bytes
}
pub(crate) fn display_pixels(
    pixels: &[[f32; 4]],
    color: [f32; 4],
    original: Option<&[u8]>,
) -> Vec<u8> {
    pixels
        .iter()
        .enumerate()
        .flat_map(|(i, pixel)| {
            display_pixel(
                *pixel,
                color,
                original.and_then(|v| v.get(i * 4..i * 4 + 4)),
            )
        })
        .collect()
}

/// Convert packed region pixels using their original full-atlas coordinates.
/// The original texture must not be indexed as though every tile starts at zero.
pub(crate) fn display_region(
    pixels: &[[f32; 4]],
    color: [f32; 4],
    original: Option<&[u8]>,
    surface_width: u32,
    region: (u32, u32, u32, u32),
) -> Vec<u8> {
    let mut bytes = vec![0; pixels.len() * 4];
    display_into(pixels, color, original, surface_width, region, &mut bytes);
    bytes
}

/// The same into bytes that are there already.
pub(crate) fn display_into(
    pixels: &[[f32; 4]],
    color: [f32; 4],
    original: Option<&[u8]>,
    surface_width: u32,
    (x, y, width, _): (u32, u32, u32, u32),
    out: &mut [u8],
) {
    let (width, across) = (width as usize, surface_width as usize);
    if width == 0 {
        return;
    }
    // Unpainted and flat areas repeat one input; the color conversion is the slow part.
    let mut last = None;
    let rows = pixels
        .chunks(width)
        .zip(out.as_chunks_mut::<4>().0.chunks_mut(width));
    for (row, (pixels, out)) in rows.enumerate() {
        let start = (y as usize + row) * across + x as usize;
        for (i, (pixel, out)) in pixels.iter().zip(out).enumerate() {
            let at = (start + i) * 4;
            let input = (*pixel, original.and_then(|v| v.get(at..at + 4)));
            *out = match last {
                Some((previous, bytes)) if previous == input => bytes,
                _ => display_pixel(input.0, color, input.1),
            };
            last = Some((input, *out));
        }
    }
}

/// What `round` gives for a value from zero to 2³¹, without a call for each texel on
/// processors whose oldest relatives cannot round. A signed number is one instruction.
#[inline]
pub(crate) fn rounded(v: f32) -> u32 {
    let whole = v as i32;
    whole as u32 + u32::from(v - whole as f32 >= 0.5)
}

#[inline]
fn display_pixel(pixel: [f32; 4], mut base: [f32; 4], raw: Option<&[u8]>) -> [u8; 4] {
    if let Some(raw) = raw {
        for c in 0..3 {
            base[c] *= srgb_to_linear(raw[c]);
        }
        base[3] *= raw[3] as f32 / 255.;
    }
    let base_pm = [
        base[0] * base[3],
        base[1] * base[3],
        base[2] * base[3],
        base[3],
    ];
    let out = painting::uv_layers::uv_over(pixel, base_pm);
    let rgb = if out[3] > 0. {
        [out[0] / out[3], out[1] / out[3], out[2] / out[3]]
    } else {
        [0.; 3]
    };
    let [r, g, b] = rgb.map(linear_to_srgb);
    [r, g, b, rounded(out[3].clamp(0., 1.) * 255.) as u8]
}
/// Colour conversion by table. Every changed texel passes through here on the way
/// to the screen, and the powers of the exact curve were most of that time.
struct SrgbTables {
    linear: [f32; 256],
    /// Smallest linear value of each byte.
    from: [f32; 257],
    /// Byte at the start of each step of [`Self::STEP`] in a float's bits.
    start: Vec<u8>,
}
impl SrgbTables {
    /// Darker values all encode to zero.
    const DARKEST: u32 = (1.0f32 / 8192.).to_bits();
    const ONE: u32 = 1.0f32.to_bits();
    const STEP: u32 = 16;

    fn exact(v: f32) -> u8 {
        let s = if v <= 0.0031308 {
            v * 12.92
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (s * 255.).round() as u8
    }
    fn new() -> Self {
        let linear = std::array::from_fn(|i| {
            let v = i as f32 / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        let from = std::array::from_fn(|byte| match byte {
            0 => 0.,
            256 => f32::INFINITY,
            _ => {
                let (mut below, mut at) = (0, Self::ONE);
                while at - below > 1 {
                    let middle = (below + at) / 2;
                    if Self::exact(f32::from_bits(middle)) as usize >= byte {
                        at = middle;
                    } else {
                        below = middle;
                    }
                }
                f32::from_bits(at)
            }
        });
        let start = (Self::DARKEST >> Self::STEP..=Self::ONE >> Self::STEP)
            .map(|step| Self::exact(f32::from_bits(step << Self::STEP)))
            .collect();
        Self {
            linear,
            from,
            start,
        }
    }
    #[inline]
    fn encode(&self, v: f32) -> u8 {
        let bits = v.to_bits();
        if !(v > 0.) || bits < Self::DARKEST {
            return 0;
        }
        if bits >= Self::ONE {
            return 255;
        }
        let step = (bits >> Self::STEP) - (Self::DARKEST >> Self::STEP);
        // A step is narrower than any byte, so that at most one more begins in it. Which
        // it is cannot be guessed, so there is no branch.
        let byte = self.start[step as usize];
        byte + u8::from(v >= self.from[byte as usize + 1])
    }
}
static SRGB: std::sync::LazyLock<SrgbTables> = std::sync::LazyLock::new(SrgbTables::new);
#[inline]
fn srgb_to_linear(v: u8) -> f32 {
    SRGB.linear[v as usize]
}
#[inline]
fn linear_to_srgb(v: f32) -> u8 {
    SRGB.encode(v)
}

#[cfg(test)]
mod blend_display_tests {
    use super::*;
    #[test]
    fn values_round_as_they_always_did() {
        let same = |v: f32| assert_eq!(rounded(v), v.round() as u32, "{v}");
        for i in 0..=2048 {
            let half = i as f32 * 0.5;
            for v in [half.next_down(), half, half.next_up()] {
                same(v.max(0.0));
            }
        }
        same(f32::NAN);
    }
    #[test]
    fn color_tables_follow_the_exact_curve() {
        for i in 0..=1_000_000 {
            let v = i as f32 / 1_000_000.;
            assert_eq!(linear_to_srgb(v), SrgbTables::exact(v), "{v}");
        }
        assert_eq!([-1., f32::NAN, 2.].map(linear_to_srgb), [0, 0, 255]);
        // The first value of every byte, the last one before it, and every step's ends.
        let steps = SrgbTables::DARKEST >> SrgbTables::STEP..=SrgbTables::ONE >> SrgbTables::STEP;
        let steps = steps.map(|step| f32::from_bits(step << SrgbTables::STEP));
        for v in SRGB.from[1..256].iter().copied().chain(steps) {
            for v in [v.next_down(), v] {
                assert_eq!(linear_to_srgb(v), SrgbTables::exact(v), "{v}");
            }
        }
        for byte in 0..=255 {
            assert_eq!(linear_to_srgb(srgb_to_linear(byte)), byte);
        }
    }
    #[test]
    fn lone_blended_layer_keeps_isolated_stack_over_colored_original() {
        let mut d = UvLayers::new(2, 2).unwrap();
        d.paint(0, vec![[0.08, 0.28, 0.16, 0.4]; 4]).unwrap();
        let color = [0.2, 0.4, 0.7, 0.8];
        let texture = [20, 128, 200, 175].repeat(4);
        let normal = composite_display(d.document(), color, Some(&texture));
        for mode in [
            UvBlendMode::Multiply,
            UvBlendMode::Screen,
            UvBlendMode::Overlay,
        ] {
            d.edit(UvLayerOp::BlendMode(0, mode)).unwrap();
            assert_eq!(
                composite_display(d.document(), color, Some(&texture)),
                normal
            );
        }
        d.edit(UvLayerOp::Create("upper".into())).unwrap();
        let id = d.document().active_layer;
        d.paint(id, vec![[0.48, 0.18, 0.3, 0.6]; 4]).unwrap();
        let under_normal = composite_display(d.document(), color, Some(&texture));
        d.edit(UvLayerOp::BlendMode(id, UvBlendMode::Screen))
            .unwrap();
        assert_ne!(
            composite_display(d.document(), color, Some(&texture)),
            under_normal
        );
    }
}

/// Whether two pictures are the same, found out by all threads.
fn same_bytes(a: Option<&[u8]>, b: Option<&painting::plane::Plane<u8>>) -> bool {
    const SHARE: usize = 1 << 20;
    match (a, b) {
        (Some(a), Some(b)) => {
            let same = |b: &[u8]| {
                let shares = a.par_chunks(SHARE).zip(b.par_chunks(SHARE));
                shares.all(|(a, b)| a == b)
            };
            a.len() == b.len() && b.peek(same)
        }
        (None, None) => true,
        _ => false,
    }
}

/// Whether an object's own picture still shows its layers, so that painting can go on.
/// Large pictures are only compared if something may have changed them.
pub(crate) fn shows_its_layers(world: &mut World, entity: Entity) -> bool {
    let Some(id) = world.get::<PaintableMesh>(entity).map(|p| p.mesh_id) else {
        return false;
    };
    let is_known = crate::mesh_painting_system::is_known(world, entity, id);
    let materials = world.get_resource::<Assets<StandardMaterial>>();
    let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity);
    let is_shown = handle
        .and_then(|h| materials?.get(&h.0))
        .is_some_and(|m| check_display(world, entity, m, is_known).is_ok());
    if is_shown && !is_known {
        crate::mesh_painting_system::is_compared(world, entity, id);
    }
    is_shown
}

pub(crate) fn validate_display(
    world: &World,
    entity: Entity,
    current: &StandardMaterial,
) -> Result<(), String> {
    check_display(world, entity, current, false)
}

/// Check who shows the paint of an object, and compare its pictures unless they are known
/// to be the same as when they were last compared.
fn check_display(
    world: &World,
    entity: Entity,
    current: &StandardMaterial,
    is_known: bool,
) -> Result<(), String> {
    let Some(p) = world.get::<PaintableMesh>(entity) else {
        return Ok(());
    };
    let Some(r) = world.get_resource::<MeshPaintingResource>() else {
        return Ok(());
    };
    let Some(layers) = r.uv_layers(p.mesh_id) else {
        return crate::project_uv::capture(world, entity, current).map(|_| ());
    };
    let t = world
        .get::<MeshPaintTexture>(entity)
        .ok_or("Missing shared UV image owner")?;
    let images = world
        .get_resource::<Assets<Image>>()
        .ok_or("Missing UV image assets")?;
    let display = images
        .get(&t.image_handle)
        .ok_or("Missing shared UV display")?;
    let (width, height) = (layers.document().width, layers.document().height);
    crate::project_assets::ImageDocument::check_direct_uv(display, width, height)?;
    if !is_known
        && !same_bytes(
            display.data.as_deref(),
            r.shared_display_bytes.get(&p.mesh_id),
        )
    {
        return Err("Shared UV display bytes changed outside its owner".into());
    }
    if t.has_paint {
        if current.base_color != Color::WHITE
            || current.base_color_texture.as_ref() != Some(&t.image_handle)
        {
            return Err("Shared UV material binding changed outside its owner".into());
        }
    } else if current.base_color != t.original_color_source
        || current.base_color_texture != t.original_texture
    {
        return Err("Shared UV original binding changed outside its owner".into());
    }
    if !crate::material_paint::owns(world, entity, current) {
        return Err("Painted roughness, metalness or height changed outside their owner".into());
    }
    let original = t
        .original_texture
        .as_ref()
        .map(|h| images.get(h).ok_or("Missing original UV image"))
        .transpose()?;
    if let Some(image) = original {
        crate::project_assets::ImageDocument::check_direct_uv(image, width, height)?;
    }
    if is_known {
        return Ok(());
    }
    if !same_bytes(
        original.and_then(|i| i.data.as_deref()),
        r.shared_original_bytes
            .get(&p.mesh_id)
            .and_then(|v| v.as_ref()),
    ) {
        return Err("Original UV image bytes changed outside its owner".into());
    }
    if !r.has_active_stroke()
        && !r.preview_owned(p.mesh_id)
        && r.get_uv_surface(p.mesh_id)
            .is_none_or(|s| !layers.active().is_on(s.atlas.surface()))
    {
        return Err("Selected UV pixels changed outside their layer owner".into());
    }
    Ok(())
}
pub(crate) fn capture(
    world: &World,
    entity: Entity,
    current: &StandardMaterial,
) -> Result<Option<(UvLayersDocument, StandardMaterial)>, String> {
    let Some(p) = world.get::<PaintableMesh>(entity) else {
        return Ok(None);
    };
    let Some(layers) = world
        .get_resource::<MeshPaintingResource>()
        .and_then(|r| r.uv_layers(p.mesh_id))
    else {
        return Ok(None);
    };
    let painting = world.resource::<MeshPaintingResource>();
    // The pictures follow from the layers. That nobody else changed them has to be looked
    // at only if somebody may have.
    let is_known = crate::mesh_painting_system::is_known(world, entity, p.mesh_id);
    check_display(world, entity, current, is_known)?;
    let work = painting.get_uv_surface(p.mesh_id);
    let holds = |s: &painting::MeshUvSurface| layers.active().is_on(s.atlas.surface());
    if !is_known && !work.is_some_and(holds) {
        return Err("Painting is not finished yet. Save again in a moment.".into());
    }
    let t = world.get::<MeshPaintTexture>(entity).unwrap();
    let mut original = current.clone();
    original.base_color = t.original_color_source;
    original.base_color_texture = t.original_texture.clone();
    crate::material_paint::unpainted(world, entity, &mut original);
    let keeps = |layer| crate::live_layers::keeps_planes(world, p.mesh_id, layer);
    Ok(Some((layers.document().recipes(keeps), original)))
}
pub(crate) fn selected(world: &World) -> Option<(Entity, u32)> {
    let e = world.get_resource::<PaintMode>()?.direct_target?;
    Some((e, world.get::<PaintableMesh>(e)?.mesh_id))
}
pub(crate) fn state(world: &mut World) -> UvLayerState {
    let mut result = UvLayerState::default();
    let receivers: Vec<_> = world
        .query::<(Entity, &PaintableMesh, Option<&Name>)>()
        .iter(world)
        .filter(|(_, p, _)| matches!(p.storage_mode, painting::MeshStorageMode::UvAtlas { .. }))
        .map(|(e, p, n)| {
            (
                e,
                p.mesh_id,
                n.map_or_else(
                    || format!("UV receiver {}", p.mesh_id),
                    |n| n.as_str().to_string(),
                ),
            )
        })
        .collect();
    let Some(r) = world.get_resource::<MeshPaintingResource>() else {
        return result;
    };
    result.receivers = receivers
        .into_iter()
        .map(|(_, id, name)| UvReceiverInfo {
            mesh_id: id,
            name,
            layered: r.uv_layers(id).is_some(),
        })
        .collect();
    result.receivers.sort_by_key(|r| r.mesh_id);
    if let Some((entity, id)) = selected(world) {
        result.receiver = Some(id);
        result.conflicted = conflicted(world, entity);
        if let Some(l) = r.uv_layers(id) {
            result.enabled = true;
            result.size = [l.document().width, l.document().height];
            #[cfg(feature = "sculpting")]
            {
                result.finer_levels = crate::sculpt_mode::has_finer_levels(world, entity);
            }
            result.layers = l
                .document()
                .layers
                .iter()
                .rev()
                .map(|l| UvLayerInfo {
                    id: l.meta.id,
                    name: l.meta.name.clone(),
                    visible: l.meta.visible,
                    opacity: l.meta.opacity,
                    locked: l.meta.locked,
                    alpha_locked: l.meta.alpha_lock,
                    blend_mode: crate::paint_tools::wire_blend(l.meta.blend_mode),
                    has_mask: l.mask.is_some(),
                    mask_enabled: l.meta.mask_enabled,
                    paint_target: match l.meta.paint_target {
                        UvPaintTarget::Color => WireTarget::Color,
                        UvPaintTarget::Mask => WireTarget::Mask,
                    },
                    is_active: l.meta.id == l_document_active(r, id),
                    live: l.live.as_ref().map(|live| pentimento_ipc::LiveLayerInfo {
                        filled: live.graph.is_some(),
                        masks: live.masks.masks.len() as u32,
                    }),
                })
                .collect();
            let bake = |redo| crate::painted_height::bake_is_next(world, entity, redo);
            result.can_undo = l.undo_count() > 0 || bake(false);
            result.can_redo = l.redo_count() > 0 || bake(true);
        }
    }
    result.projection_preview = world
        .get_resource::<crate::projection_painting::LiveUvPreview>()
        .is_some_and(|p| p.active());
    result.active = result.projection_preview
        || crate::brush_presets::active(world)
        || world
            .get_resource::<crate::projection_painting::PendingUvApplies>()
            .is_some_and(|p| p.bytes() > 0);
    result.can_undo &= !result.active && !result.conflicted;
    result.can_redo &= !result.active && !result.conflicted;
    result.notice = world
        .get_resource::<PaintMode>()
        .and_then(|p| p.target_notice.clone());
    result
}
/// Whether something other than the painting tools changed this object's paint.
/// Canvas paint shown over direct paint is ours; layers merge the two on demand.
pub(crate) fn conflicted(world: &World, entity: Entity) -> bool {
    let (Some(p), Some(r)) = (
        world.get::<PaintableMesh>(entity),
        world.get_resource::<MeshPaintingResource>(),
    ) else {
        return false;
    };
    r.history_conflicted(p.mesh_id)
        && !(r.uv_layers(p.mesh_id).is_none()
            && world
                .get_resource::<crate::ProjectionTargets>()
                .is_some_and(|t| t.displays(entity)))
}
fn l_document_active(r: &MeshPaintingResource, id: u32) -> u32 {
    r.uv_layers(id).unwrap().document().active_layer
}

/// Objects painted both directly and through a canvas become layered, the only
/// form that stores both.
pub(crate) fn merge_mixed_paint(world: &mut World) -> Result<(), String> {
    let mixed: Vec<Entity> = world
        .query::<(Entity, &PaintableMesh)>()
        .iter(world)
        .filter(|(entity, p)| {
            let r = world.get_resource::<MeshPaintingResource>();
            r.is_some_and(|r| {
                r.uv_layers(p.mesh_id).is_none()
                    && r.get_uv_surface(p.mesh_id)
                        .is_some_and(|s| s.atlas.surface().pixels().iter().any(|p| p[3] > 0.0))
            }) && world
                .get_resource::<crate::ProjectionTargets>()
                .is_some_and(|t| t.painted_over(*entity).is_some())
        })
        .map(|(entity, _)| entity)
        .collect();
    if mixed.is_empty() {
        return Ok(());
    }
    mixed
        .into_iter()
        .try_for_each(|entity| enable(world, entity))?;
    // Saving checks the displayed image, so publish the merged one now.
    world
        .run_system_cached(crate::mesh_painting_system::upload_mesh_dirty_tiles)
        .map_err(|_| "Merged paint could not be displayed.")?;
    crate::mesh_painting_system::sync_mesh_paint_owners(world);
    Ok(())
}
pub(crate) fn enable(world: &mut World, entity: Entity) -> Result<(), String> {
    let p = world
        .get::<PaintableMesh>(entity)
        .ok_or("Choose a UV receiver")?
        .clone();
    if world
        .resource::<MeshPaintingResource>()
        .uv_layers(p.mesh_id)
        .is_some()
    {
        return Ok(());
    }
    let painting::MeshStorageMode::UvAtlas { resolution: (w, h) } = p.storage_mode else {
        return Err("PTex UV layers are unavailable".into());
    };
    if world
        .query::<&PaintableMesh>()
        .iter(world)
        .filter(|mesh| mesh.mesh_id == p.mesh_id)
        .count()
        != 1
    {
        return Err("UV migration refuses duplicate receiver identities".into());
    }
    let mesh_handle = world
        .get::<Mesh3d>(entity)
        .ok_or("Missing UV mesh")?
        .0
        .clone();
    let texture = world
        .get::<MeshPaintTexture>(entity)
        .ok_or("Missing installed UV owner")?;
    if !world
        .resource::<MeshPaintingResource>()
        .verified_installed_owner(
            p.mesh_id,
            entity,
            mesh_handle.id(),
            p.storage_mode,
            texture.image_handle.id(),
            texture.original_texture.as_ref().map(|h| h.id()),
        )
    {
        return Err(
            "UV migration refuses replaced entity, mesh, storage or image identities".into(),
        );
    }
    let geometry = crate::project_assets::MeshDocument::capture(
        world
            .resource::<Assets<Mesh>>()
            .get(&mesh_handle)
            .ok_or("Missing UV mesh asset")?,
    )?;
    geometry.validate()?;
    if !geometry.has_uv0() {
        return Err("UV migration requires UV0 geometry".into());
    }
    let current_handle = world
        .get::<MeshMaterial3d<StandardMaterial>>(entity)
        .ok_or("Missing UV material")?
        .0
        .clone();
    let current = world
        .resource::<Assets<StandardMaterial>>()
        .get(&current_handle)
        .ok_or("Missing UV material asset")?
        .clone();
    let original = if let Some(targets) = world.get_resource::<crate::ProjectionTargets>() {
        targets.document_material(
            entity,
            &current_handle,
            &current,
            world.resource::<Assets<StandardMaterial>>(),
        )?
    } else {
        current
    };
    let projected = world
        .get_resource::<crate::ProjectionTargets>()
        .is_some_and(|t| !t.document_layers(entity).is_empty());
    if projected {
        world
            .resource::<crate::ProjectionTargets>()
            .validate_layer_migration(world, entity)?;
        crate::project_uv::capture_layer_migration(world, entity, &original)?;
    } else {
        crate::project_uv::capture(world, entity, &original)?;
    }
    let texture = world
        .get::<MeshPaintTexture>(entity)
        .ok_or("Missing UV image owner")?;
    let images = world.resource::<Assets<Image>>();
    let r = world.resource::<MeshPaintingResource>();
    let bytes = |handle: &Handle<Image>| images.get(handle)?.data.as_deref();
    let own = r.shared_original_bytes.get(&p.mesh_id);
    if !same_bytes(
        bytes(&texture.image_handle),
        r.shared_display_bytes.get(&p.mesh_id),
    ) || !same_bytes(
        texture.original_texture.as_ref().and_then(bytes),
        own.and_then(Option::as_ref),
    ) {
        return Err(
            "UV migration refuses externally changed direct or original image bytes".into(),
        );
    }
    let raw = world
        .resource::<MeshPaintingResource>()
        .get_uv_surface(p.mesh_id)
        .ok_or("Wait for UV setup")?
        .atlas
        .surface()
        .pixels()
        .to_vec();
    let projection = world
        .get_resource::<crate::ProjectionTargets>()
        .map(|t| t.document_layers(entity))
        .unwrap_or_default();
    let layer = |id: usize, name: String, pixels: Vec<[f32; 4]>| UvLayerDocument {
        meta: UvLayerMeta {
            id: id as u32,
            name,
            blend_mode: UvBlendMode::Normal,
            visible: true,
            opacity: 1.,
            locked: false,
            alpha_lock: false,
            mask_enabled: false,
            paint_target: UvPaintTarget::Color,
        },
        mask: None,
        material: None,
        height: None,
        live: None,
        live_mask: None,
        shading: None,
        pixels: pixels.into(),
    };
    // A canvas projected over direct paint used that paint's texture as its base.
    // Keep it on top, and give new strokes an empty layer above both.
    let direct_below = !projection.is_empty()
        && original.base_color_texture.as_ref() == Some(&texture.image_handle);
    let mut data = Vec::new();
    let mut raw = Some(raw);
    if direct_below {
        data.push(layer(0, "Layer 1".into(), raw.take().unwrap()));
    }
    for (plane, pixels) in projection {
        if pixels.len() != w as usize * h as usize {
            if pixels.iter().flatten().all(|v| v.to_bits() == 0) {
                continue;
            }
            return Err("Legacy projection dimensions differ; keep the project unchanged and use a matching UV receiver".into());
        }
        data.push(layer(
            data.len(),
            format!("Canvas {plane} snapshot"),
            pixels,
        ));
    }
    let (name, pixels) = match raw {
        Some(raw) => ("Layer 1", raw),
        None => ("Layer 2", vec![[0.; 4]; w as usize * h as usize]),
    };
    data.push(layer(data.len(), name.into(), pixels));
    for layer in &data {
        if layer
            .pixels
            .iter()
            .any(|p| p[3] > 0. && p[..3].iter().any(|v| *v > p[3]))
        {
            return Err("Legacy pixels are not associated RGBA; migration refuses normalization or data loss".into());
        }
    }
    let doc = UvLayersDocument {
        width: w,
        height: h,
        seam_padding: world
            .resource::<MeshPaintingResource>()
            .get_uv_surface(p.mesh_id)
            .unwrap()
            .seam_padding,
        active_layer: data.len() as u32 - 1,
        next_id: data.len() as u32,
        compositor: UV_COMPOSITOR.into(),
        layers: data,
    };
    let layers = UvLayers::restore(doc)?;
    let t = world
        .get::<MeshPaintTexture>(entity)
        .ok_or("Missing UV texture owner")?
        .clone();
    let display = world
        .resource::<Assets<Image>>()
        .get(&t.image_handle)
        .and_then(|i| i.data.clone())
        .ok_or("Missing CPU UV display")?;
    let original_bytes = t
        .original_texture
        .as_ref()
        .and_then(|h| world.resource::<Assets<Image>>().get(h))
        .and_then(|i| i.data.clone());
    {
        let mut r = world.resource_mut::<MeshPaintingResource>();
        if projected {
            r.accept_layer_migration(p.mesh_id);
        }
        r.uv_layers.insert(p.mesh_id, layers);
        r.shared_display_bytes.insert(p.mesh_id, display.into());
        r.shared_original_bytes
            .insert(p.mesh_id, original_bytes.map(Into::into));
        r.sync_active_layer(p.mesh_id);
    }
    if let Some(mut targets) = world.get_resource_mut::<crate::ProjectionTargets>() {
        targets.detach_shared(entity, (w, h));
    }
    let mut material = world.resource_mut::<Assets<StandardMaterial>>();
    let mut m = material.get_mut(&current_handle).unwrap();
    m.base_color = t.original_color_source;
    m.base_color_texture = t.original_texture.clone();
    drop(m);
    drop(material);
    world.get_mut::<MeshPaintTexture>(entity).unwrap().has_paint = false;
    if let Some(mut p) = world.get_mut::<crate::ProjectionTarget>(entity) {
        p.storage_mode = painting::MeshStorageMode::UvAtlas { resolution: (w, h) };
    }
    if let Some(mut projection) = world.get_resource_mut::<crate::ProjectionMode>() {
        projection.live_projection = false;
    }
    Ok(())
}

pub(crate) fn command(world: &mut World, command: &PaintCommand) -> bool {
    let shared_selected = selected(world).is_some_and(|(_, id)| {
        world
            .resource::<MeshPaintingResource>()
            .uv_layers(id)
            .is_some()
    });
    if world
        .get_resource::<crate::projection_painting::LiveUvPreview>()
        .is_some_and(|p| p.active())
        && matches!(
            command,
            PaintCommand::CancelUvProjection | PaintCommand::SetLiveProjection { enabled: false }
        )
    {
        crate::projection_painting::cancel_uv_preview(world);
        return true;
    }
    if shared_selected
        && !matches!(
            command,
            PaintCommand::ProjectToScene | PaintCommand::CancelUvProjection
        )
        && world
            .get_resource::<bevy::ecs::message::Messages<crate::ProjectionEvent>>()
            .is_some_and(|m| {
                m.iter_current_update_messages()
                    .any(|event| matches!(event, crate::ProjectionEvent::ProjectToScene))
            })
    {
        crate::direct_uv_tool::error(
            world,
            "Wait for the pending UV Apply commit before changing source or target state",
        );
        return true;
    }
    let preview_active = world
        .get_resource::<crate::projection_painting::LiveUvPreview>()
        .is_some_and(|p| p.active());
    if matches!(command, PaintCommand::CancelUvProjection) {
        crate::projection_painting::cancel_uv_preview(world);
        return true;
    }
    if shared_selected {
        if let PaintCommand::SetLiveProjection { enabled } = command {
            if *enabled {
                if let Err(message) = crate::projection_painting::begin_uv_preview(world) {
                    crate::direct_uv_tool::error(world, &message);
                }
            } else {
                crate::projection_painting::cancel_uv_preview(world);
            }
            return true;
        }
    }
    if preview_active
        && matches!(
            command,
            PaintCommand::UvLayers { .. } | PaintCommand::SetTarget { .. }
        )
    {
        crate::direct_uv_tool::error(
            world,
            "Apply or cancel the UV preview before changing its layer, receiver, history or painting target",
        );
        return true;
    }
    if preview_active
        && matches!(command, PaintCommand::ProjectToScene)
        && world
            .get_resource::<crate::projection_painting::PendingUvApplies>()
            .is_some_and(|p| p.bytes() > 0)
    {
        crate::direct_uv_tool::error(world, "The UV preview Apply is already pending");
        return true;
    }
    if matches!(command, PaintCommand::ProjectToScene)
        && selected(world).is_some_and(|(_, id)| {
            world
                .resource::<MeshPaintingResource>()
                .uv_layers(id)
                .is_some()
        })
        && (crate::brush_presets::active(world)
            || world
                .get_resource::<crate::FrontendScenePointerInput>()
                .is_some_and(|s| s.has_scene_press()))
    {
        crate::direct_uv_tool::error(
            world,
            "Finish or cancel the source or UV stroke before Apply",
        );
        return true;
    }
    if shared_selected && matches!(command, PaintCommand::ProjectToScene) {
        if let Err(message) = crate::projection_painting::admit_uv_apply(world) {
            crate::direct_uv_tool::error(world, &message);
            return true;
        }
    }
    let PaintCommand::UvLayers { command } = command else {
        return false;
    };
    if let Command::Live { command } = command
        && crate::live_layers::note_command(world, command)
    {
        return true;
    }
    let locked = crate::brush_presets::active(world)
        || world
            .get_resource::<crate::FrontendScenePointerInput>()
            .is_some_and(|s| s.has_scene_press())
        || world
            .get_resource::<bevy::ecs::message::Messages<crate::ProjectionEvent>>()
            .is_some_and(|m| !m.is_empty());
    let result = (|| -> Result<(), String> {
        if locked {
            return Err(
                "Finish or cancel painting and pending projection before editing UV layers".into(),
            );
        }
        crate::mesh_painting_system::sync_mesh_paint_owners(world);
        if let Command::SelectReceiver { mesh_id } = command {
            let matches: Vec<_> = world
                .query::<(Entity, &PaintableMesh)>()
                .iter(world)
                .filter(|(_, p)| p.mesh_id == *mesh_id)
                .map(|(e, _)| e)
                .collect();
            if matches.len() != 1 {
                return Err("Unknown or ambiguous UV receiver".into());
            }
            world.resource_mut::<PaintMode>().direct_target = Some(matches[0]);
            return Ok(());
        }
        let (e, id) = selected(world).ok_or("Select the UV receiver first")?;
        if world
            .resource::<MeshPaintingResource>()
            .history_conflicted(id)
            && !matches!(command, Command::Enable)
        {
            return Err("UV owner is conflicted; reopen the owned project".into());
        }
        if matches!(command, Command::Enable) {
            return enable(world, e);
        }
        if matches!(command, Command::Undo | Command::Redo) {
            let success = if matches!(command, Command::Undo) {
                crate::undo_mesh_paint(world, e)
            } else {
                crate::redo_mesh_paint(world, e)
            };
            return if success {
                Ok(())
            } else {
                Err("UV layer history is unavailable or conflicted".into())
            };
        }
        if let Command::Live { command } = command {
            return crate::live_layers::edit_command(world, id, command);
        }
        if let Command::MergeDown { layer_id } = command {
            // Whatever is live in either of the two becomes fixed.
            crate::live_layers::settled(world, id, |layers, layer| {
                let place = |id| layers.layers.iter().position(|l| l.meta.id == id);
                let (upper, other) = (place(*layer_id), place(layer));
                upper == other || upper == other.map(|i| i + 1)
            })?;
        }
        let op = match command {
            Command::AddMask { layer_id } => UvLayerOp::AddMask(*layer_id),
            Command::RemoveMask { layer_id } => UvLayerOp::RemoveMask(*layer_id),
            Command::MaskEnabled { layer_id, enabled } => {
                UvLayerOp::MaskEnabled(*layer_id, *enabled)
            }
            Command::PaintTarget { layer_id, target } => UvLayerOp::PaintTarget(
                *layer_id,
                match target {
                    WireTarget::Color => UvPaintTarget::Color,
                    WireTarget::Mask => UvPaintTarget::Mask,
                },
            ),
            Command::Create { name } => UvLayerOp::Create(name.clone()),
            Command::Duplicate { layer_id } => UvLayerOp::Duplicate(*layer_id),
            Command::Delete { layer_id } => UvLayerOp::Delete(*layer_id),
            Command::Select { layer_id } => UvLayerOp::Select(*layer_id),
            Command::Rename { layer_id, name } => UvLayerOp::Rename(*layer_id, name.clone()),
            Command::Reorder {
                layer_id,
                new_index,
            } => UvLayerOp::Reorder(*layer_id, *new_index),
            Command::Visible { layer_id, visible } => UvLayerOp::Visible(*layer_id, *visible),
            Command::Opacity { layer_id, opacity } => UvLayerOp::Opacity(*layer_id, *opacity),
            Command::Lock { layer_id, locked } => UvLayerOp::Lock(*layer_id, *locked),
            Command::BlendMode { layer_id, mode } => {
                UvLayerOp::BlendMode(*layer_id, crate::paint_tools::engine_blend(*mode))
            }
            Command::AlphaLock { layer_id, locked } => UvLayerOp::AlphaLock(*layer_id, *locked),
            Command::MergeDown { layer_id } => UvLayerOp::MergeDown(*layer_id),
            _ => unreachable!(),
        };
        world
            .resource_mut::<MeshPaintingResource>()
            .edit_uv_layer(id, op)?;
        Ok(())
    })();
    if let Err(message) = result {
        crate::direct_uv_tool::error(world, message);
    }
    true
}

pub(crate) fn install(
    world: &mut World,
    entity: Entity,
    id: u32,
    mut document: UvLayersDocument,
    material: Handle<StandardMaterial>,
) {
    document.make_room();
    let original = world
        .resource::<Assets<StandardMaterial>>()
        .get(&material)
        .unwrap()
        .clone();
    let c = original.base_color.to_linear();
    let color = [c.red, c.green, c.blue, c.alpha];
    let original_bytes = original
        .base_color_texture
        .as_ref()
        .and_then(|h| world.resource::<Assets<Image>>().get(h))
        .and_then(|i| i.data.clone());
    let (width, height) = (document.width, document.height);
    let pixels = document.composite();
    let display = shown_pixels(&pixels, width, color, original_bytes.as_deref());
    let bound = pixels.par_iter().any(|p| p[3] > 0.);
    drop(pixels);
    let mut surface = painting::MeshUvSurface::new(id, width, height, document.seam_padding);
    // What a file holds came packed, and all of it was only looked at.
    document.rest();
    let active = document.active_layer;
    let active = document.layers.iter().find(|l| l.meta.id == active);
    active.unwrap().show_on(surface.atlas.surface_mut());
    crate::project_uv::put(
        world,
        entity,
        material,
        crate::project_uv::Shown {
            surface,
            display,
            bound,
            color,
        },
    );
    let mut r = world.resource_mut::<MeshPaintingResource>();
    r.uv_layers.insert(id, UvLayers::restore(document).unwrap());
}

/// Give an object's paint another texture size, carrying every layer over.
pub(crate) fn resize(world: &mut World, entity: Entity, size: u32) -> Result<(), String> {
    if !pentimento_ipc::PAINT_TEXTURE_SIZES.contains(&size) {
        return Err("Choose one of the offered texture sizes".into());
    }
    let paintable = *world
        .get::<PaintableMesh>(entity)
        .ok_or("Choose an object first")?;
    let id = paintable.mesh_id;
    let r = world.resource::<MeshPaintingResource>();
    if r.has_active_stroke() || r.has_projection_preview() || r.history_conflicted(id) {
        return Err("Finish or cancel the stroke or projection preview first".into());
    }
    let mut document = r
        .uv_layers(id)
        .ok_or("This object's paint has no layers")?
        .document()
        .clone();
    let (width, height) = (document.width, document.height);
    let longest = width.max(height);
    if longest == size {
        return Ok(());
    }
    let scaled = |v: u32| (v as u64 * size as u64 / longest as u64).max(1) as u32;
    (document.width, document.height) = (scaled(width), scaled(height));
    let channels: usize = document.layers.iter().map(UvLayerDocument::channels).sum();
    let texels = document.width as usize * document.height as usize;
    painting::uv_layers::check_room(texels.saturating_mul(channels)).map_err(
        |_| "These layers do not fit at that size. Merge some first or choose a smaller size.",
    )?;
    let handle = world
        .get::<MeshMaterial3d<StandardMaterial>>(entity)
        .ok_or("Missing material")?
        .0
        .clone();
    let current = world
        .resource::<Assets<StandardMaterial>>()
        .get(&handle)
        .ok_or("Missing material")?
        .clone();
    validate_display(world, entity, &current)?;
    let texture = world
        .get::<MeshPaintTexture>(entity)
        .ok_or("Missing paint texture")?
        .clone();
    let surface = {
        let mesh = world.get::<Mesh3d>(entity).ok_or("Missing mesh")?.0.id();
        world.init_resource::<crate::surface_cache::SurfaceCache>();
        world
            .resource_scope(
                |world, mut cache: Mut<crate::surface_cache::SurfaceCache>| {
                    cache.atlas(
                        &world.resource_ref::<Assets<Mesh>>(),
                        mesh,
                        (document.width, document.height),
                    )
                },
            )
            .ok_or("This object's layout does not fit that size")?
    };
    for layer in &mut document.layers {
        use painting::surface_fill::resample;
        move_planes(
            layer,
            |plane| resample(&surface, plane, width),
            |plane| resample(&surface, plane, width),
        );
    }
    // The object's own texture lies below the paint texel for texel.
    let original_texture = match &texture.original_texture {
        None => None,
        Some(handle) => {
            let mut images = world.resource_mut::<Assets<Image>>();
            let image = images.get(handle).ok_or("Missing original texture")?;
            let resized = resized_image(image, document.width, document.height)
                .ok_or("This object's own texture cannot be resized")?;
            Some(images.add(resized))
        }
    };
    replace(world, entity, document, original_texture)
}

/// Bring every plane of a layer to another layout of the texture.
fn move_planes(
    layer: &mut UvLayerDocument,
    texels: impl Fn(&[[f32; 4]]) -> Vec<[f32; 4]>,
    values: impl Fn(&[[f32; 1]]) -> Vec<[f32; 1]>,
) {
    let mut pixels = texels(&layer.pixels);
    painting::pixel_filter::keep_valid(&mut pixels, None);
    layer.pixels = pixels.into();
    if let Some(material) = &mut layer.material {
        *material = texels(material)
            .into_iter()
            .map(|p| painting::material::over(p, 1.0, [0.0; 4]))
            .collect();
    }
    let moved = |plane: &[f32]| values(bytemuck::cast_slice(plane)).into_iter();
    if let Some(height) = &mut layer.height {
        *height = moved(height).map(|[v]| v).collect();
    }
    let shares = [&mut layer.mask, &mut layer.live_mask];
    let shares = shares.into_iter().flatten();
    let shading = layer.shading.iter_mut().flat_map(|s| s.planes_mut());
    for plane in shares.chain(shading) {
        *plane = moved(plane).map(|[v]| v.clamp(0.0, 1.0)).collect();
    }
}

/// Exchange all paint of a layered object. `original_texture` lies below it.
fn replace(
    world: &mut World,
    entity: Entity,
    document: UvLayersDocument,
    original_texture: Option<Handle<Image>>,
) -> Result<(), String> {
    let paintable = *world
        .get::<PaintableMesh>(entity)
        .ok_or("Choose an object first")?;
    let id = paintable.mesh_id;
    let handle = world
        .get::<MeshMaterial3d<StandardMaterial>>(entity)
        .ok_or("Missing material")?
        .0
        .clone();
    let color = world
        .get::<MeshPaintTexture>(entity)
        .ok_or("Missing paint texture")?
        .original_color_source;
    crate::material_paint::release(world, entity);
    {
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let mut material = materials.get_mut(&handle).ok_or("Missing material")?;
        material.base_color = color;
        material.base_color_texture = original_texture;
    }
    let resolution = (document.width, document.height);
    world
        .entity_mut(entity)
        .remove::<MeshPaintTexture>()
        .insert(PaintableMesh {
            storage_mode: painting::MeshStorageMode::UvAtlas { resolution },
            ..paintable
        });
    if let Some(mut target) = world.get_mut::<crate::ProjectionTarget>(entity) {
        target.storage_mode = painting::MeshStorageMode::UvAtlas { resolution };
    }
    if let Some(mut targets) = world.get_resource_mut::<crate::ProjectionTargets>() {
        targets.detach_shared(entity, resolution);
    }
    world
        .resource_mut::<MeshPaintingResource>()
        .forget_owner(id);
    install(world, entity, id, document, handle);
    crate::mesh_painting_system::sync_mesh_paint_owners(world);
    Ok(())
}

/// Size of the texture that lies on an object, if one does.
#[cfg(any(feature = "sculpting", feature = "mesh_editing"))]
pub(crate) fn texture_size(world: &World, entity: Entity) -> Option<(u32, u32)> {
    if let Some(paintable) = world.get::<PaintableMesh>(entity)
        && let painting::MeshStorageMode::UvAtlas { resolution } = paintable.storage_mode
    {
        return Some(resolution);
    }
    let material = &world.get::<MeshMaterial3d<StandardMaterial>>(entity)?.0;
    let materials = world.get_resource::<Assets<StandardMaterial>>()?;
    let texture = materials.get(material)?.base_color_texture.as_ref()?;
    let image = world.get_resource::<Assets<Image>>()?.get(texture)?;
    Some((image.width(), image.height()))
}

/// Everything painted on an object, for one layout of its texture.
#[cfg(any(feature = "sculpting", feature = "mesh_editing"))]
pub(crate) struct PlacedPaint {
    layers: Option<UvLayersDocument>,
    /// The object's own texture, below the paint.
    texture: Option<Handle<Image>>,
}

#[cfg(any(feature = "sculpting", feature = "mesh_editing"))]
impl PlacedPaint {
    pub fn take(world: &mut World, entity: Entity) -> Result<Self, String> {
        let handle = &world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .ok_or("Missing material")?
            .0;
        let current = world
            .resource::<Assets<StandardMaterial>>()
            .get(handle)
            .ok_or("Missing material")?
            .clone();
        if world.get::<MeshPaintTexture>(entity).is_none() {
            return Ok(Self {
                layers: None,
                texture: current.base_color_texture,
            });
        }
        enable(world, entity)?;
        let id = world
            .get::<PaintableMesh>(entity)
            .ok_or("Missing paint owner")?
            .mesh_id;
        let layers = world.resource::<MeshPaintingResource>().uv_layers(id);
        let layers = layers.map(|layers| layers.document().clone());
        let texture = world.get::<MeshPaintTexture>(entity);
        Ok(Self {
            layers,
            texture: texture.and_then(|t| t.original_texture.clone()),
        })
    }

    /// The same paint in another layout of the same size.
    pub fn carried(
        &self,
        world: &mut World,
        (width, height): (u32, u32),
        places: &[Vec2],
    ) -> Result<Self, String> {
        use painting::surface_fill::carry;
        let mut layers = self.layers.clone();
        for layer in layers.iter_mut().flat_map(|l| &mut l.layers) {
            move_planes(
                layer,
                |plane| carry(places, plane, width),
                |plane| carry(places, plane, width),
            );
        }
        let texture = match &self.texture {
            None => None,
            Some(handle) => {
                let mut images = world.resource_mut::<Assets<Image>>();
                let mut image = images
                    .get(handle)
                    .ok_or("Missing original texture")?
                    .clone();
                let data = image.data.as_ref();
                let data = data.filter(|d| d.len() == places.len() * 4);
                let data = data.filter(|_| (image.width(), image.height()) == (width, height));
                let data = data.ok_or("This object's own texture cannot be moved.")?;
                let texels: Vec<[f32; 4]> = data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| p.map(f32::from))
                    .collect();
                let moved = carry(places, &texels, width).into_iter();
                image.data = Some(moved.flat_map(|p| p.map(|v| v.round() as u8)).collect());
                Some(images.add(image))
            }
        };
        Ok(Self { layers, texture })
    }

    /// Make this the paint of the object.
    pub fn put(&self, world: &mut World, entity: Entity) -> Result<(), String> {
        if let Some(layers) = &self.layers {
            return replace(world, entity, layers.clone(), self.texture.clone());
        }
        let handle = world
            .get::<MeshMaterial3d<StandardMaterial>>(entity)
            .ok_or("Missing material")?
            .0
            .clone();
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let mut material = materials.get_mut(&handle).ok_or("Missing material")?;
        material.base_color_texture = self.texture.clone();
        Ok(())
    }
}

/// Bring the paint of an object along to some texels of its texture, each with the place
/// where it lies now. All others keep theirs to the last bit.
#[cfg(feature = "mesh_editing")]
pub(crate) fn move_texels(
    world: &mut World,
    entity: Entity,
    moves: &[(u32, Vec2)],
) -> Result<(), String> {
    let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity);
    let handle = handle.ok_or("Missing material")?.0.clone();
    let painted = world.get::<MeshPaintTexture>(entity);
    let texture = match painted {
        Some(painted) => painted.original_texture.clone(),
        None => {
            let materials = world.resource::<Assets<StandardMaterial>>();
            let material = materials.get(&handle).ok_or("Missing material")?;
            material.base_color_texture.clone()
        }
    };
    if painted.is_some() {
        enable(world, entity)?;
    }
    let moved = texture.map(|handle| moved_image(world, &handle, moves));
    let moved = moved.transpose()?;
    // Paint that is shown covers the object's own texture.
    let mut is_bound = true;
    if let Some(paintable) = world.get::<PaintableMesh>(entity)
        && world.get::<MeshPaintTexture>(entity).is_some()
    {
        let id = paintable.mesh_id;
        let original = moved.as_ref().map(|image| {
            let data = world.resource::<Assets<Image>>().get(image);
            let data = data.and_then(|image| image.data.clone());
            (image.id(), data.unwrap_or_default())
        });
        world
            .resource_mut::<MeshPaintingResource>()
            .move_texels(id, moves, original);
        if let Some(mut texture) = world.get_mut::<MeshPaintTexture>(entity) {
            is_bound = !texture.has_paint;
            if moved.is_some() {
                texture.original_texture = moved.clone();
            }
        }
    }
    if let Some(image) = moved.filter(|_| is_bound) {
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let mut material = materials.get_mut(&handle).ok_or("Missing material")?;
        material.base_color_texture = Some(image);
    }
    Ok(())
}

/// A copy of a texture with some texels from elsewhere. Another object may show the
/// texture itself.
#[cfg(feature = "mesh_editing")]
fn moved_image(
    world: &mut World,
    handle: &Handle<Image>,
    moves: &[(u32, Vec2)],
) -> Result<Handle<Image>, String> {
    let mut images = world.resource_mut::<Assets<Image>>();
    let mut image = images
        .get(handle)
        .ok_or("Missing original texture")?
        .clone();
    let (width, height) = (image.width(), image.height());
    let count = width as usize * height as usize * 4;
    let data = image.data.as_mut().filter(|data| data.len() == count);
    let data = data.ok_or("This object's own texture cannot be moved.")?;
    let mut texels: Vec<[f32; 4]> = Vec::with_capacity(count / 4);
    texels.extend(data.as_chunks::<4>().0.iter().map(|p| p.map(f32::from)));
    painting::surface_fill::carry_some(moves, &mut texels, width, |p| p.map(f32::round));
    for (texel, _) in moves {
        let texel = *texel as usize;
        data[texel * 4..][..4].copy_from_slice(&texels[texel].map(|v| v as u8));
    }
    Ok(images.add(image))
}

/// A copy of an sRGB image at another size.
fn resized_image(image: &Image, width: u32, height: u32) -> Option<Image> {
    let size = image.texture_descriptor.size;
    let data = image.data.as_ref()?;
    if data.len() != size.width as usize * size.height as usize * 4 {
        return None;
    }
    let taps = size
        .width
        .div_ceil(width)
        .max(size.height.div_ceil(height))
        .max(1);
    let texel = |x: i64, y: i64| {
        let x = x.clamp(0, size.width as i64 - 1) as usize;
        let y = y.clamp(0, size.height as i64 - 1) as usize;
        let raw = &data[(y * size.width as usize + x) * 4..][..4];
        let a = raw[3] as f32 / 255.0;
        [
            srgb_to_linear(raw[0]) * a,
            srgb_to_linear(raw[1]) * a,
            srgb_to_linear(raw[2]) * a,
            a,
        ]
    };
    let mut bytes = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0.0f32; 4];
            for ty in 0..taps {
                for tx in 0..taps {
                    let place = |v: u32, t: u32, to: u32, from: u32| {
                        (v as f32 + (t as f32 + 0.5) / taps as f32) / to as f32 * from as f32 - 0.5
                    };
                    let (u, v) = (
                        place(x, tx, width, size.width),
                        place(y, ty, height, size.height),
                    );
                    let (fx, fy) = (u - u.floor(), v - v.floor());
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let k = (if dx == 1 { fx } else { 1.0 - fx })
                            * (if dy == 1 { fy } else { 1.0 - fy });
                        let p = texel(u.floor() as i64 + dx, v.floor() as i64 + dy);
                        for (s, p) in sum.iter_mut().zip(p) {
                            *s += p * k;
                        }
                    }
                }
            }
            let a = sum[3] / (taps * taps) as f32;
            let c = |v: f32| linear_to_srgb(if sum[3] > 0.0 { v / sum[3] } else { 0.0 });
            bytes.extend([c(sum[0]), c(sum[1]), c(sum[2]), (a * 255.0).round() as u8]);
        }
    }
    let mut out = image.clone();
    out.texture_descriptor.size.width = width;
    out.texture_descriptor.size.height = height;
    out.data = Some(bytes);
    Some(out)
}
