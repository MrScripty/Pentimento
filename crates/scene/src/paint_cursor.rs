//! Brush outline and size shortcuts for paint mode.
//!
//! On an object the outline lies on the surface and bends with it, showing the
//! true footprint of the next dab. On a canvas it is flat, in canvas pixels.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use pentimento_ipc::{PaintCommand, PaintTarget, PaintTool, UiToBevy};

use crate::frontend_input::FrontendInputBlockState;
use crate::mesh_paint_mode::{main_camera, nearest};
use crate::surface_cache::SurfaceCache;
use crate::{ActiveCanvasPlane, CanvasPlane, MeshPaintState, PaintMode};

const SEGMENTS: usize = 64;

/// Points of the outline in world space; empty when the brush is not over a target.
#[derive(Resource, Default)]
pub(crate) struct PaintCursor {
    pub outline: Vec<Vec3>,
    pub center: Option<(Vec3, Vec3)>,
}

pub struct PaintCursorPlugin;

impl Plugin for PaintCursorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PaintCursor>().add_systems(
            Update,
            (
                handle_paint_shortcuts,
                (update_paint_cursor, draw_canvas_frame, draw_paint_cursor)
                    .chain()
                    .after(crate::mesh_painting_system::process_mesh_paint_events),
            ),
        );
    }
}

/// Letters and digits that work while painting. Tool letters come from the
/// catalog the panels show, so a tooltip and its key cannot disagree.
fn shortcut(world: &World, keys: &ButtonInput<KeyCode>) -> Option<PaintCommand> {
    let settings = crate::paint_tools::snapshot(world);
    if keys.just_pressed(KeyCode::KeyX) {
        return Some(PaintCommand::SwapColors);
    }
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let step = i32::from(keys.just_pressed(KeyCode::BracketRight))
        - i32::from(keys.just_pressed(KeyCode::BracketLeft));
    if step != 0 {
        let brush = crate::direct_uv_tool::brush(world)?.brush_preset;
        if shift {
            return Some(PaintCommand::SetBrushHardness {
                hardness: (brush.hardness + step as f32 * 0.1).clamp(0.0, 1.0),
            });
        }
        let size = brush.max_size;
        // Proportional steps feel even across the range, but always change.
        let size = if step > 0 {
            (size * 1.15).max(size + 1.0)
        } else {
            (size / 1.15).min(size - 1.0)
        };
        return Some(PaintCommand::SetBrushSize {
            size: size
                .round()
                .clamp(1.0, crate::brush_ui::MAX_PAINT_BRUSH_SIZE),
        });
    }
    if shift {
        return None;
    }
    const DIGITS: [KeyCode; 10] = [
        KeyCode::Digit0,
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
        KeyCode::Digit9,
    ];
    if let Some(digit) = DIGITS.iter().position(|k| keys.just_pressed(*k)) {
        let opacity = if digit == 0 { 1.0 } else { digit as f32 / 10.0 };
        return Some(PaintCommand::SetBrushOpacity { opacity });
    }
    let tool = PaintTool::STRIP.into_iter().find(|tool| {
        tool.info()
            .shortcut
            .and_then(|letter| letter_key(&letter))
            .is_some_and(|key| keys.just_pressed(key))
    })?;
    // The eraser key also puts the eraser down again.
    let tool = if tool == PaintTool::Eraser && settings.tool == PaintTool::Eraser {
        PaintTool::Brush
    } else {
        tool
    };
    Some(PaintCommand::SelectTool { tool })
}

pub(crate) fn letter_key(letter: &str) -> Option<KeyCode> {
    Some(match letter {
        "A" => KeyCode::KeyA,
        "B" => KeyCode::KeyB,
        "C" => KeyCode::KeyC,
        "D" => KeyCode::KeyD,
        "E" => KeyCode::KeyE,
        "F" => KeyCode::KeyF,
        "G" => KeyCode::KeyG,
        "H" => KeyCode::KeyH,
        "I" => KeyCode::KeyI,
        "J" => KeyCode::KeyJ,
        "K" => KeyCode::KeyK,
        "L" => KeyCode::KeyL,
        "M" => KeyCode::KeyM,
        "N" => KeyCode::KeyN,
        "O" => KeyCode::KeyO,
        "P" => KeyCode::KeyP,
        "Q" => KeyCode::KeyQ,
        "R" => KeyCode::KeyR,
        "S" => KeyCode::KeyS,
        "T" => KeyCode::KeyT,
        "U" => KeyCode::KeyU,
        "V" => KeyCode::KeyV,
        "W" => KeyCode::KeyW,
        "X" => KeyCode::KeyX,
        "Y" => KeyCode::KeyY,
        "Z" => KeyCode::KeyZ,
        _ => return None,
    })
}

fn handle_paint_shortcuts(world: &mut World) {
    let Some(keys) = world.get_resource::<ButtonInput<KeyCode>>() else {
        return;
    };
    let modified = keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
    ]);
    if modified
        || keys.get_just_pressed().next().is_none()
        || !world.get_resource::<PaintMode>().is_some_and(|p| p.active)
        || world
            .get_resource::<FrontendInputBlockState>()
            .is_some_and(|b| b.blocks_keyboard())
        || crate::brush_presets::active(world)
    {
        return;
    }
    if let Some(command) = shortcut(world, keys) {
        crate::dispatch_brush_ui_command(world, &UiToBevy::PaintCommand(command));
    }
}

fn update_paint_cursor(world: &mut World) {
    let outline = locate(world).unwrap_or_default();
    *world.resource_mut::<PaintCursor>() = outline;
}

fn locate(world: &mut World) -> Option<PaintCursor> {
    let mode = world.get_resource::<PaintMode>().filter(|p| p.active)?;
    let target = mode.target;
    let blocked = world
        .get_resource::<FrontendInputBlockState>()
        .is_some_and(|b| b.blocks_pointer());
    let painting = world
        .get_resource::<MeshPaintState>()
        .is_some_and(|s| s.current_stroke.is_some());
    if blocked && !painting {
        return None;
    }
    let cursor = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .iter(world)
        .next()?
        .cursor_position()?;
    let tools = &world.get_resource::<PaintMode>()?.tools;
    // A steadied brush trails behind the pointer.
    let cursor = tools.trail.filter(|_| painting).unwrap_or(cursor);
    let size = if tools.settings.tool.is_brush() {
        crate::direct_uv_tool::brush(world)?.brush_preset.max_size
    } else {
        // Fill, gradient and picker work from a point.
        1.0
    };
    match target {
        PaintTarget::DirectUv => surface_outline(world, cursor, size),
        PaintTarget::Canvas => canvas_outline(world, cursor, size),
    }
}

fn surface_outline(world: &mut World, cursor: Vec2, size: f32) -> Option<PaintCursor> {
    let (entity, hit) = nearest(world, cursor)?;
    if !crate::paint_receivers::eligible(world, entity) {
        return None;
    }
    let transform = *world.get::<GlobalTransform>(entity)?;
    let mesh = world.get::<Mesh3d>(entity)?.0.id();
    let surface = world.resource_scope(|world, mut cache: Mut<SurfaceCache>| {
        cache.surface(&world.resource_ref::<Assets<Mesh>>(), mesh)
    })?;
    let affine = transform.affine();
    let linear = Mat3::from(affine.matrix3);
    let inverse = affine.inverse();
    let radius = size * painting::SURFACE_BRUSH_UNIT * 0.5;
    let displaced = world.get::<crate::painted_height::Displaced>(entity);
    let displaced = displaced.and_then(|displaced| displaced.surface());
    // Walk outward along the surface so the outline follows folds and corners.
    const STEPS: usize = 8;
    let (x, y) = hit.normal.any_orthonormal_pair();
    let outline = (0..=SEGMENTS)
        .map(|i| {
            let turn = std::f32::consts::TAU * i as f32 / SEGMENTS as f32;
            let mut heading = x * turn.cos() + y * turn.sin();
            let mut position = hit.world_pos;
            let mut normal = hit.normal;
            let mut reached = None;
            for _ in 0..STEPS {
                let step = radius / STEPS as f32;
                let next = inverse.transform_point3(position + heading * step);
                let Some(point) = surface.closest_point(next, linear, step * 2.0) else {
                    break;
                };
                position = affine.transform_point3(point.position);
                reached = Some(point);
                let p = surface.face_positions(point.face).map(|p| linear * p);
                let face = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or(normal);
                normal = if face.dot(normal) < 0.0 { -face } else { face };
                heading = (heading - normal * heading.dot(normal)).normalize_or(heading);
            }
            // Paint lies on the surface itself, but a displaced one is seen elsewhere.
            if let (Some(point), Some((shown, _))) = (reached, &displaced) {
                position = affine.transform_point3(shown.position(&point));
            }
            position + normal * (radius * 0.01).max(0.001)
        })
        .collect();
    Some(PaintCursor {
        outline,
        center: Some((crate::painted_height::seen(world, entity, &hit), hit.normal)),
    })
}

fn canvas_outline(world: &mut World, cursor: Vec2, size: f32) -> Option<PaintCursor> {
    let entity = world.get_resource::<ActiveCanvasPlane>()?.entity?;
    let (camera, view) = main_camera(world)?;
    let ray = camera.viewport_to_world(&view, cursor).ok()?;
    let transform = *world.get::<GlobalTransform>(entity)?;
    let plane = world.get::<CanvasPlane>(entity)?;
    let (_, uv) = crate::paint_mode::ray_plane_intersection(
        ray,
        &transform,
        plane.world_width,
        plane.world_height,
    )?;
    let pixel = Vec2::new(
        plane.world_width / plane.width as f32,
        plane.world_height / plane.height as f32,
    );
    // Canvas rows run downward from the top edge.
    let center = Vec2::new(
        (uv.x - 0.5) * plane.world_width,
        (0.5 - uv.y) * plane.world_height,
    );
    let toward_camera = if transform
        .affine()
        .inverse()
        .transform_point3(view.translation())
        .z
        < 0.0
    {
        -1.0
    } else {
        1.0
    };
    let place = |p: Vec2| transform.transform_point(p.extend(0.001 * toward_camera));
    Some(PaintCursor {
        outline: (0..=SEGMENTS)
            .map(|i| {
                let turn = std::f32::consts::TAU * i as f32 / SEGMENTS as f32;
                place(center + Vec2::from_angle(turn) * pixel * size * 0.5)
            })
            .collect(),
        center: None,
    })
}

/// An empty canvas is transparent, so its edge shows where it can be painted.
fn draw_canvas_frame(
    mode: Res<PaintMode>,
    active: Res<ActiveCanvasPlane>,
    canvases: Query<(&CanvasPlane, &GlobalTransform, &InheritedVisibility)>,
    mut gizmos: Gizmos,
) {
    if !mode.active || mode.target != PaintTarget::Canvas {
        return;
    }
    let Some((plane, transform, _)) = active
        .entity
        .and_then(|e| canvases.get(e).ok())
        .filter(|(_, _, visible)| visible.get())
    else {
        return;
    };
    for (scale, color) in [(1.0, Color::WHITE), (1.004, Color::BLACK)] {
        let half = Vec2::new(plane.world_width, plane.world_height) * 0.5 * scale;
        let corners = [
            (-1.0, -1.0),
            (1.0, -1.0),
            (1.0, 1.0),
            (-1.0, 1.0),
            (-1.0, -1.0),
        ]
        .map(|(x, y)| transform.transform_point(Vec3::new(x * half.x, y * half.y, 0.0)));
        gizmos.linestrip(corners, color);
    }
}

/// Light and dark lines side by side stay visible over any paint color.
fn draw_paint_cursor(cursor: Res<PaintCursor>, mode: Res<PaintMode>, mut gizmos: Gizmos) {
    if let Some((from, to)) = mode.tools.gradient {
        gizmos.line(from, to, Color::WHITE);
        gizmos.line(from + Vec3::Y * 0.002, to + Vec3::Y * 0.002, Color::BLACK);
    }
    if cursor.outline.is_empty() {
        return;
    }
    gizmos.linestrip(cursor.outline.iter().copied(), Color::WHITE);
    if let Some((center, normal)) = cursor.center {
        let grow = |p: &Vec3| center + (*p - center) * 1.03 + normal * 0.0005;
        gizmos.linestrip(cursor.outline.iter().map(grow), Color::BLACK);
    } else {
        let middle = cursor.outline.iter().sum::<Vec3>() / cursor.outline.len() as f32;
        gizmos.linestrip(
            cursor.outline.iter().map(|p| middle + (*p - middle) * 1.03),
            Color::BLACK,
        );
    }
}
