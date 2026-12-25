//! Camera dependent detail and the brush cursor.

use super::{BrushAdjustMode, SculptState, SculptingData};
use crate::camera::MainCamera;
use crate::pixel_coverage::{PixelCoverageState, estimate_pixel_coverage_cpu};
use crate::render_camera::{ActiveRenderCamera, RenderCamera};
use crate::sculpt_picking::PointerView;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use sculpting::{ScreenSpaceConfig, TessellationMode};

/// Update the pipeline's screen-space configuration from the camera.
///
/// This is essential for tessellation to work correctly - without valid
/// camera data, edge length calculations will be wrong.
pub(super) fn update_sculpt_screen_config(
    sculpt_state: Res<SculptState>,
    mut sculpting_data: ResMut<SculptingData>,
    camera_query: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    if !sculpt_state.active {
        return;
    }

    let Ok((camera, camera_transform)) = camera_query.single() else {
        warn!("update_sculpt_screen_config: no camera found");
        return;
    };

    let Ok(window) = windows.single() else {
        warn!("update_sculpt_screen_config: no window found");
        return;
    };

    // Extract model matrix before mutable borrow of pipeline
    let model_matrix = sculpting_data.model_matrix.unwrap_or(Mat4::IDENTITY);

    if let Some(pipeline) = &mut sculpting_data.pipeline {
        // Build view-projection matrix
        let view_matrix = camera_transform.affine().inverse();
        let projection = camera.clip_from_view();
        let view_projection = projection * view_matrix;

        // Log the first update to verify values are reasonable
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            info!(
                "update_sculpt_screen_config: viewport={}x{}, camera_pos={:?}",
                window.width(),
                window.height(),
                camera_transform.translation()
            );
        }

        // Use the model matrix (local-to-world) so tessellation correctly
        // evaluates screen-space edge lengths from local-space vertex positions.
        let screen_config = ScreenSpaceConfig::with_model_matrix(
            view_projection,
            model_matrix,
            window.width(),
            window.height(),
        );

        pipeline.update_screen_config(screen_config);
    }
}

/// Update the pipeline's vertex budget from the render camera's pixel coverage.
///
/// When in `BudgetCurvature` tessellation mode, this system:
/// 1. Reads the render camera's transform and projection
/// 2. Projects all mesh triangles through the render camera
/// 3. Counts pixel coverage (with backface culling + frustum clipping)
/// 4. Updates the pipeline's vertex budget
///
/// The scan visits every triangle, so it runs only when the view or the published
/// surface changed, and never during a stroke.
pub(super) fn update_sculpt_budget(
    sculpt_state: Res<SculptState>,
    mut sculpting_data: ResMut<SculptingData>,
    mut coverage_state: ResMut<PixelCoverageState>,
    render_camera_query: Query<(&RenderCamera, &GlobalTransform)>,
    active_render_camera: Res<ActiveRenderCamera>,
    mut measured: Local<Option<(Mat4, UVec2, u64)>>,
) {
    if !sculpt_state.active {
        *measured = None;
        return;
    }
    if sculpt_state.current_stroke_id.is_some() {
        return;
    }

    // Only run for BudgetCurvature mode
    if sculpt_state.tessellation_config.mode != TessellationMode::BudgetCurvature {
        return;
    }

    // Need an active render camera
    let Some(render_cam_entity) = active_render_camera.entity else {
        return;
    };

    let Ok((render_camera, render_cam_transform)) = render_camera_query.get(render_cam_entity)
    else {
        return;
    };

    let model_matrix = sculpting_data.model_matrix.unwrap_or(Mat4::IDENTITY);
    let view_projection = render_camera.view_projection(render_cam_transform);
    let inputs = (
        view_projection * model_matrix,
        render_camera.resolution,
        sculpting_data.geometry_revision,
    );
    if *measured == Some(inputs) {
        return;
    }
    *measured = Some(inputs);

    // Compute pixel coverage across all chunks
    let mut total_coverage: u32 = 0;

    if let Some(chunked_mesh) = &sculpting_data.chunked_mesh {
        for chunk in chunked_mesh.chunks.values() {
            total_coverage += estimate_pixel_coverage_cpu(
                chunk.mesh.positions(),
                chunk.mesh.triangles().as_flattened(),
                &model_matrix,
                &view_projection,
                render_camera.resolution,
            );
        }

        // Clamp to max possible pixels
        let max_pixels = render_camera.total_pixels();
        total_coverage = total_coverage.min(max_pixels);
    }

    // Update coverage state resource
    coverage_state.pixel_count = total_coverage;
    coverage_state.max_vertices = render_camera.max_vertices_for_mesh(total_coverage as f32);
    coverage_state.stale = false;

    // Update pipeline budget
    if let Some(pipeline) = &mut sculpting_data.pipeline {
        pipeline.update_budget_from_coverage(total_coverage);
    }
}

/// Render the sculpt brush gizmo: a wire circle at the brush radius aligned to the
/// surface normal and to its mirror images, plus a falloff profile curve showing hardness and falloff shape.
pub(super) fn render_sculpt_brush_gizmo(
    sculpt_state: Res<SculptState>,
    mut gizmos: Gizmos,
    camera_query: Query<(&Camera, &GlobalTransform), With<MainCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    transforms: Query<&GlobalTransform>,
    sculpting_data: Res<SculptingData>,
) {
    if !sculpt_state.active {
        return;
    }
    let (Some(target), Some(mesh)) = (sculpt_state.target_entity, &sculpting_data.chunked_mesh)
    else {
        return;
    };
    let (Ok((camera, camera_transform)), Ok(window), Ok(transform)) = (
        camera_query.single(),
        windows.single(),
        transforms.get(target),
    ) else {
        return;
    };
    // While F resizes the brush, the pointer is a slider and the circle stays put.
    let cursor = match sculpt_state.adjust_mode {
        BrushAdjustMode::None => window.cursor_position(),
        _ => sculpt_state.adjust_start_cursor,
    };
    let Some(cursor) = cursor else {
        return;
    };
    let view = PointerView {
        camera,
        camera_transform,
        transform,
        displacement: sculpting_data.displacement.as_deref(),
    };
    let Some(hit) = view.hit(cursor, mesh) else {
        return;
    };
    let (world_pos, world_normal) = (hit.seen, hit.normal);

    // The brush is a sphere in mesh space: draw it there, so a scaled object shows
    // the area that is really affected.
    let affine = transform.affine();
    let inverse = affine.inverse();
    let Some(normal) = (affine.matrix3.transpose() * world_normal).try_normalize() else {
        return;
    };
    let guides = sculpting_data.guides.is_drawing();
    let radius = match guides {
        true => view.length_of(5.0, world_pos),
        false => sculpt_state.brush_radius,
    };
    // Small offset along normal to prevent z-fighting with the mesh surface
    let center = inverse.transform_point3(world_pos) + normal * (radius * 0.005);
    // Orient the falloff profile so its "up" direction faces the camera.
    let to_camera = inverse.transform_point3(camera_transform.translation()) - center;
    let up = (to_camera - normal * to_camera.dot(normal))
        .try_normalize()
        .unwrap_or_else(|| normal.any_orthonormal_vector());
    let across = normal.cross(up);

    let segments = 48;
    let ring = |segment: i32| {
        let angle = segment as f32 / segments as f32 * std::f32::consts::TAU;
        center + (across * angle.cos() + up * angle.sin()) * radius
    };
    let mirrored =
        (1..8).filter(|image| (0..3).all(|a| image >> a & 1 == 0 || sculpt_state.symmetry[a]));
    for image in std::iter::once(0).chain(mirrored) {
        let sign = |axis: i32| if image >> axis & 1 == 1 { -1.0 } else { 1.0 };
        let signs = Vec3::new(sign(0), sign(1), sign(2));
        gizmos.linestrip(
            (0..=segments).map(|i| transform.transform_point(ring(i) * signs)),
            Color::srgba(0.3, 0.7, 1.0, if image == 0 { 0.8 } else { 0.35 }),
        );
    }

    if guides {
        return;
    }
    gizmos.linestrip(
        (0..=segments).map(|i| {
            let x = i as f32 / segments as f32 * 2.0 - 1.0;
            let weight = sculpt_state
                .brush_falloff
                .evaluate_with_hardness(x.abs(), sculpt_state.brush_hardness);
            let height = weight * radius * 0.4;
            transform.transform_point(center + across * (x * radius) + up * height)
        }),
        Color::srgba(0.3, 0.7, 1.0, 0.4),
    );
}
