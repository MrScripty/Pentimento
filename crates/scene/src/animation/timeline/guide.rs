//! Editing guides are transient. Use the selected object's transform to
//! display bind-space distances correctly even with nonuniform scaling.
use super::{Animation, Selected};
use bevy::prelude::*;
use pentimento_ipc::WeightBrush;
use std::f32::consts::TAU;

#[derive(Default, Reflect, GizmoConfigGroup)]
struct Overlay;

pub(super) fn install(app: &mut App) {
    if app.is_plugin_added::<bevy::gizmos::GizmoPlugin>() {
        // Bind joints lie inside the surface. Keep just this group's guides
        // visible through it, without changing selection or transform gizmos.
        app.insert_gizmo_config(
            Overlay,
            GizmoConfig {
                depth_bias: -1.,
                ..default()
            },
        )
        .add_systems(
            PostUpdate,
            draw.after(TransformSystems::Propagate)
                .run_if(resource_exists::<Guide>),
        );
    }
}

#[derive(Resource)]
pub(super) struct Guide {
    pub object: Entity,
    pub brush: WeightBrush,
}

pub(super) fn show(
    world: &mut World,
    object: Entity,
    brush: Option<WeightBrush>,
) -> Result<(), String> {
    if let Some(brush) = brush {
        let animation = world
            .get::<Animation>(object)
            .ok_or("Choose an object with joints")?;
        animation.check_brush(brush)?;
        world.insert_resource(Guide { object, brush });
    } else {
        world.remove_resource::<Guide>();
    }
    Ok(())
}

fn draw(
    guide: Res<Guide>,
    config: Res<GizmoConfigStore>,
    objects: Query<(&GlobalTransform, &Animation), With<Selected>>,
    mut gizmos: Gizmos<Overlay>,
) {
    // Picture capture temporarily hides editor overlays.
    if !config.config::<DefaultGizmoConfigGroup>().0.enabled {
        return;
    }
    let Ok((place, animation)) = objects.get(guide.object) else {
        return;
    };
    let brush = guide.brush;
    if animation.check_brush(brush).is_err() {
        return;
    }
    let center = Vec3::from(brush.center);
    let border = Color::srgb(0.52, 0.97, 0.72);
    let core = Color::srgb(1., 0.77, 0.3);
    for (radius, color) in [
        (brush.radius, border),
        (brush.hardness * brush.radius, core),
    ] {
        if radius == 0. {
            continue;
        }
        for (x, y) in [(Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z), (Vec3::Y, Vec3::Z)] {
            gizmos.linestrip(
                (0..=64).map(|i| {
                    let (s, c) = (i as f32 * TAU / 64.).sin_cos();
                    place.transform_point(center + (s * x + c * y) * radius)
                }),
                color,
            );
        }
    }
    let Ok(bindings) = animation.rig.bindings() else {
        return;
    };
    let at = |i: usize| place.transform_point(bindings[i].inverse().transform_point3(Vec3::ZERO));
    let source = Color::srgb(0.26, 0.78, 1.);
    for (index, bone) in animation.rig.bones.iter().enumerate() {
        let color = if index == brush.source {
            source
        } else if index == brush.destination {
            core
        } else {
            Color::WHITE
        };
        if let Some(parent) = bone.parent {
            gizmos.line(at(index), at(parent), color);
        }
        if index == brush.source || index == brush.destination {
            let radius = place
                .transform_vector(
                    Vec3::X * brush.radius * if index == brush.source { 0.06 } else { 0.04 },
                )
                .length();
            gizmos.sphere(Isometry3d::from_translation(at(index)), radius, color);
        }
    }
}
