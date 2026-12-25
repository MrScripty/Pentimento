//! Lines over the edited object: running tools, their guides and the handles.

use super::MeshEditState;
use super::control::{Controls, Running};
use super::session::Session;
use super::view::Sighting;
use crate::gizmo::draw_handles;
use bevy::prelude::*;
use pentimento_ipc::{CoordinateSpace, GizmoAxis, ModelOperation};

const GUIDE: Color = Color::srgb(1.0, 0.85, 0.1);
const REFUSED: Color = Color::srgb(1.0, 0.25, 0.2);

/// Lines of the running tool, and the handles for moving.
pub(super) fn draw_lines(
    state: Res<MeshEditState>,
    cameras: Query<(&Camera, &GlobalTransform, Option<&Projection>), With<crate::MainCamera>>,
    mut gizmos: Gizmos,
) {
    let (Some(session), Ok(camera)) = (&state.session, cameras.single()) else {
        return;
    };
    let Some(view) = Sighting::through(camera) else {
        return;
    };
    let controls = &state.controls;
    let mut line = |a: Vec3, b: Vec3, color: Color| {
        gizmos.line(view.lifted(a), view.lifted(b), color);
    };
    match &controls.running {
        Some(Running::Loop { lines, .. }) => {
            for [a, b] in lines {
                line(*a, *b, GUIDE);
            }
        }
        Some(Running::Knife {
            knife,
            hover,
            way,
            blocked,
            ..
        }) => {
            let world = |p: &Vec3| session.space.world.transform_point3(*p);
            for [a, b] in knife.lines() {
                line(world(&a), world(&b), GUIDE);
            }
            let color = if *blocked { REFUSED } else { GUIDE };
            for pair in way.windows(2) {
                line(world(&pair[0]), world(&pair[1]), color);
            }
            if let Some(point) = hover {
                let at = view.lifted(world(&point.place));
                gizmos.circle(view.facing(at), 5.0 * view.pixel_size(at), color);
            }
        }
        Some(Running::Box { from, to }) => {
            let corners = [*from, Vec2::new(to.x, from.y), *to, Vec2::new(from.x, to.y)];
            let points = corners.map(|corner| view.in_front(corner));
            for i in 0..4 {
                gizmos.line(points[i], points[(i + 1) % 4], Color::WHITE);
            }
        }
        Some(Running::Drag(drag)) => draw_drag(controls, drag, &view, session, &mut gizmos),
        Some(Running::Press { .. }) | None => {
            if let Some(pivot) = controls.pivot
                && let Some(geometry) = controls.handles(&view, pivot)
            {
                draw_handles(
                    &mut gizmos,
                    &controls.gizmo,
                    &geometry,
                    pivot,
                    Quat::IDENTITY,
                );
            }
        }
    }
}

/// The axis a movement is held to, and the reach of soft selection.
fn draw_drag(
    controls: &Controls,
    drag: &super::drag::Drag,
    view: &Sighting,
    session: &Session,
    gizmos: &mut Gizmos,
) {
    let turn = match drag.space {
        CoordinateSpace::Global => Quat::IDENTITY,
        CoordinateSpace::Local => session.space.rotation,
    };
    let used = match drag.axis {
        GizmoAxis::None => [false; 3],
        GizmoAxis::X => [true, false, false],
        GizmoAxis::Y => [false, true, false],
        GizmoAxis::Z => [false, false, true],
        GizmoAxis::XY => [true, true, false],
        GizmoAxis::XZ => [true, false, true],
        GizmoAxis::YZ => [false, true, true],
    };
    let colors = [
        Color::srgb(0.95, 0.25, 0.25),
        Color::srgb(0.35, 0.85, 0.25),
        Color::srgb(0.3, 0.45, 1.0),
    ];
    let long = 2000.0 * view.pixel_size(drag.pivot);
    for (i, axis) in [Vec3::X, Vec3::Y, Vec3::Z].into_iter().enumerate() {
        if used[i] {
            let way = turn * axis * long;
            gizmos.line(drag.pivot - way, drag.pivot + way, colors[i]);
        }
    }
    let soft = match drag.order.operation {
        ModelOperation::Move { soft, .. }
        | ModelOperation::Rotate { soft, .. }
        | ModelOperation::Scale { soft, .. } => soft,
        _ => 0.0,
    };
    if soft > 0.0 && controls.is_busy() {
        gizmos.circle(view.facing(drag.pivot), soft, Color::WHITE);
    }
}
