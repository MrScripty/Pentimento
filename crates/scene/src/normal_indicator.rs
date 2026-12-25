//! Surface normal indicator - displays mesh normal at cursor position.
//!
//! Shows a visual indicator of the surface normal wherever the cursor
//! intersects meshes in the scene, unless a brush tool shows its own outline.

use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::mesh_paint_mode::nearest;

/// Resource controlling the normal indicator visualization
#[derive(Resource)]
pub struct NormalIndicatorState {
    /// Whether the indicator is enabled
    pub enabled: bool,
    /// Color of the normal line (core)
    pub color: Color,
    /// Color of the outline for contrast against any background
    pub outline_color: Color,
    /// Length of the normal line in world units
    pub length: f32,
    /// Cached hit data from last frame
    pub current_hit: Option<NormalIndicatorHit>,
}

/// Cached hit information for rendering
#[derive(Clone)]
pub struct NormalIndicatorHit {
    /// World position of the intersection
    pub position: Vec3,
    /// Surface normal at the intersection (normalized)
    pub normal: Vec3,
}

impl Default for NormalIndicatorState {
    fn default() -> Self {
        Self {
            enabled: true,
            color: Color::srgb(0.5, 0.5, 0.5), // Neutral grey
            outline_color: Color::srgb(0.0, 0.0, 0.0), // Black outline
            length: 0.25,                      // Short indicator
            current_hit: None,
        }
    }
}

/// Find the visible surface under the cursor while no brush tool is active.
/// Painting and sculpting show their own outline there instead.
fn update_normal_indicator(world: &mut World) {
    let hit = locate(world);
    world.resource_mut::<NormalIndicatorState>().current_hit = hit;
}

fn locate(world: &mut World) -> Option<NormalIndicatorHit> {
    if !world.resource::<NormalIndicatorState>().enabled
        || world
            .get_resource::<crate::PaintMode>()
            .is_some_and(|p| p.active)
        || world
            .get_resource::<crate::EditModeState>()
            .is_some_and(|m| m.mode != pentimento_ipc::EditMode::None)
        || world
            .get_resource::<crate::FrontendInputBlockState>()
            .is_some_and(|b| b.blocks_pointer())
    {
        return None;
    }
    let cursor = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .iter(world)
        .next()?
        .cursor_position()?;
    let (entity, hit) = nearest(world, cursor)?;
    Some(NormalIndicatorHit {
        position: crate::painted_height::seen(world, entity, &hit),
        normal: hit.normal,
    })
}

/// System that renders the normal indicator as a gizmo line
/// Uses double-pass rendering for visibility against any background
fn render_normal_indicator(indicator: Res<NormalIndicatorState>, mut gizmos: Gizmos) {
    if !indicator.enabled {
        return;
    }

    if let Some(ref hit) = indicator.current_hit {
        let start = hit.position;
        let end = hit.position + hit.normal * indicator.length;

        // Pass 1: Draw dark outline (slightly longer for halo effect)
        let outline_end = hit.position + hit.normal * (indicator.length * 1.1);
        gizmos.line(start, outline_end, indicator.outline_color);

        // Pass 2: Draw grey core on top
        gizmos.line(start, end, indicator.color);
    }
}

/// Plugin for the normal indicator feature
pub struct NormalIndicatorPlugin;

impl Plugin for NormalIndicatorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NormalIndicatorState>().add_systems(
            Update,
            (
                update_normal_indicator,
                render_normal_indicator.after(update_normal_indicator),
            ),
        );
    }
}
