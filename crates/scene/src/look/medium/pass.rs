//! Draws the medium in the renderer.
//!
//! The order within a frame matters. The medium comes after everything that the engine
//! and others draw before the pass of transparent objects, which includes the sky, and
//! particles come after the blur of a lens, which has no depth of theirs. The engine
//! names no place between its own steps there. So [`take_places`] exchanges two of its
//! steps, transparent objects and tone mapping, for the same with a step of ours just
//! before. Whatever is ordered before or after the engine's steps stays so.

use super::{Before, Drifted, Numbers, PACE, ROUND};
use bevy::asset::uuid_handle;
use bevy::core_pipeline::core_3d::{
    main_opaque_pass_3d, main_transparent_pass_3d, prepare_core_3d_depth_textures,
};
use bevy::core_pipeline::tonemapping::tonemapping;
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader};
use bevy::ecs::schedule::ScheduleCleanupPolicy;
use bevy::image::ToExtents;
use bevy::pbr::{
    MeshPipeline, MeshPipelineKey, MeshPipelineSystems, MeshPipelineViewLayoutKey,
    MeshPipelineViewLayouts, MeshViewBindGroup, ViewKeyCache,
};
use bevy::post_process::dof::DepthOfField;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::render_resource::binding_types::{
    texture_2d, texture_depth_2d, texture_depth_2d_multisampled, uniform_buffer,
};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::texture::TextureCache;
use bevy::render::view::{ExtractedView, ViewDepthStencilTexture, ViewTarget};
use bevy::render::{GpuResourceAppExt, Render, RenderApp, RenderStartup, RenderSystems};

const SHADER: Handle<Shader> = uuid_handle!("5a0f2f35-0d8c-4d0b-9d0f-0c8f5b8f6a37");
/// Gathered light and the distance up to which it was gathered.
const GATHERED: TextureFormat = TextureFormat::Rgba16Float;

pub(super) struct PassPlugin;

impl Plugin for PassPlugin {
    fn build(&self, app: &mut App) {
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        app.world_mut()
            .resource_mut::<Assets<Shader>>()
            .insert(&SHADER, shader())
            .expect("the handle is a fixed one");
        let render = app.sub_app_mut(RenderApp);
        render
            .init_gpu_resource::<SpecializedRenderPipelines<Pipelines>>()
            .add_systems(RenderStartup, set_up.after(MeshPipelineSystems))
            .add_systems(
                Render,
                (
                    readable_depth
                        .in_set(RenderSystems::Prepare)
                        .before(prepare_core_3d_depth_textures),
                    prepare.in_set(RenderSystems::PrepareBindGroups),
                ),
            );
    }

    fn finish(&self, app: &mut App) {
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        if !render.world().contains_resource::<RenderDevice>() {
            return;
        }
        if let Err(problem) = take_places(render) {
            error!("Water and haze cannot be shown: {problem}");
        }
    }
}

/// Put our steps directly before two of the engine's.
fn take_places(render: &mut SubApp) -> Result<(), String> {
    let only = ScheduleCleanupPolicy::RemoveSystemsOnlyAllowBreakages;
    render
        .world_mut()
        .schedule_scope(Core3d, |world, schedule| {
            let mut remove = |found: Result<usize, _>, what: &str| match found {
                Ok(1) => Ok(()),
                other => Err(format!("{what} is not where it was: {other:?}")),
            };
            remove(
                schedule.remove_systems_in_set(main_transparent_pass_3d, world, only),
                "the pass of transparent objects",
            )?;
            schedule.add_systems(
                draw_medium
                    .pipe(main_transparent_pass_3d)
                    .after(main_opaque_pass_3d)
                    .in_set(Core3dSystems::MainPass),
            );
            remove(
                schedule.remove_systems_in_set(tonemapping, world, only),
                "tone mapping",
            )?;
            schedule.add_systems(
                draw_specks
                    .pipe(tonemapping)
                    .in_set(Core3dSystems::PostProcess),
            );
            Ok(())
        })
}

/// A file of this folder, which tests may read anew to try changes.
fn text(name: &str, built_in: &str) -> String {
    #[cfg(test)]
    if let Some(folder) = std::env::var_os("PENTIMENTO_MEDIUM_SHADERS") {
        return std::fs::read_to_string(std::path::Path::new(&folder).join(name)).unwrap();
    }
    let _ = name;
    built_in.to_owned()
}

fn shader() -> Shader {
    let whole = [
        // Imports have to come first.
        text("pass.wesl", include_str!("shaders/pass.wesl")),
        text("medium.wesl", include_str!("shaders/medium.wesl")),
        text("specks.wesl", include_str!("shaders/specks.wesl")),
    ];
    Shader::from_wesl(whole.concat(), "medium/pass.wesl")
}

/// The shader's `Water`.
#[derive(Clone, ShaderType)]
struct Water {
    medium: Numbers,
    drifted: [Vec4; 3],
    swayed: f32,
    radius: f32,
    lens_scale: f32,
    lens_focus: f32,
    lens_length: f32,
    lens_most: f32,
    pad: Vec2,
}

impl Water {
    fn of(before: &Before, lens: Option<&DepthOfField>, clip_from_view: &Mat4) -> Self {
        let Drifted(moved) = before.drifted;
        let drifted = |shell: i32| {
            // As in the shader, where a box is as wide.
            let side = 3.0 * f64::from(1 << (2 * shell));
            let share = (PACE.as_dvec3() * moved / side).map(|v| v.rem_euclid(1.0));
            share.as_vec3().extend(0.0)
        };
        let mut water = Self {
            medium: Numbers::of(&before.medium),
            drifted: [0, 1, 2].map(drifted),
            swayed: (moved / ROUND).rem_euclid(1.0) as f32,
            radius: before.medium.speck_size / 2000.0,
            lens_scale: 0.0,
            lens_focus: 1.0,
            lens_length: 0.0,
            lens_most: 0.0,
            pad: Vec2::ZERO,
        };
        if let Some(lens) = lens {
            // What the engine works out for its blur.
            let length = 0.5 * lens.sensor_height * clip_from_view.y_axis.y;
            water.lens_scale = length * length / (lens.sensor_height * lens.aperture_f_stops);
            water.lens_focus = lens.focal_distance;
            water.lens_length = length;
            water.lens_most = lens.max_circle_of_confusion_diameter;
        }
        water
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Step {
    March,
    Soften,
    Dim,
    Scatter,
    Specks,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    step: Step,
    view: MeshPipelineViewLayoutKey,
    format: TextureFormat,
    samples: u32,
    shafts: bool,
    surrounded: bool,
    /// Tables of textures that this graphics card has.
    probes: bool,
    patterns: bool,
}

#[derive(Resource)]
struct Pipelines {
    /// One triangle that covers the view.
    vertex: VertexState,
    /// How the engine describes a view to shaders.
    views: MeshPipelineViewLayouts,
}

fn set_up(
    mut commands: Commands,
    whole: Res<FullscreenShader>,
    views: Res<MeshPipelineViewLayouts>,
) {
    commands.insert_resource(Pipelines {
        vertex: whole.to_vertex_state(),
        views: views.clone(),
    });
}

fn layout(multisampled: bool, shafts: bool) -> BindGroupLayoutDescriptor {
    let depths = match multisampled {
        true => texture_depth_2d_multisampled(),
        false => texture_depth_2d(),
    };
    let mut entries = BindGroupLayoutEntries::sequential(
        ShaderStages::FRAGMENT,
        (
            uniform_buffer::<Water>(false).visibility(ShaderStages::VERTEX_FRAGMENT),
            depths,
        ),
    )
    .to_vec();
    if shafts {
        let gathered = texture_2d(TextureSampleType::Float { filterable: false });
        entries.push(gathered.build(2, ShaderStages::FRAGMENT));
    }
    BindGroupLayoutDescriptor::new("medium", &entries)
}

/// Colours are changed, and what was transparent stays so.
fn blend(from: BlendFactor, to: BlendFactor) -> BlendState {
    let part = |src_factor, dst_factor| BlendComponent {
        src_factor,
        dst_factor,
        operation: BlendOperation::Add,
    };
    BlendState {
        color: part(from, to),
        alpha: part(BlendFactor::Zero, BlendFactor::One),
    }
}

impl SpecializedRenderPipeline for Pipelines {
    type Key = Key;

    fn specialize(&self, key: Key) -> RenderPipelineDescriptor {
        let of_view = self.views.get_view_layout(key.view);
        let multisampled = key.view.contains(MeshPipelineViewLayoutKey::MULTISAMPLED);
        let mut defs: Vec<ShaderDefVal> = vec!["SHADOW_FILTER_METHOD_HARDWARE_2X2".into()];
        let mut define = |wanted: bool, name: &str| {
            if wanted {
                defs.push(name.into());
            }
        };
        define(multisampled, "MULTISAMPLED");
        define(
            key.view.contains(MeshPipelineViewLayoutKey::ATMOSPHERE),
            "ATMOSPHERE",
        );
        define(key.shafts, "SHAFTS");
        define(key.surrounded, "ENVIRONMENT_MAP");
        define(key.probes, "MULTIPLE_LIGHT_PROBES_IN_ARRAY");
        define(key.patterns, "CLUSTERED_DECALS_ARE_USABLE");
        define(key.patterns, "LIGHT_TEXTURES");
        let (entry, blend) = match key.step {
            Step::March => ("march", None),
            Step::Soften => ("soften", None),
            Step::Dim => ("dim", Some(blend(BlendFactor::Zero, BlendFactor::Src))),
            Step::Scatter => ("scatter", Some(blend(BlendFactor::One, BlendFactor::One))),
            Step::Specks => (
                "speck_light",
                Some(blend(BlendFactor::One, BlendFactor::One)),
            ),
        };
        let vertex = match key.step {
            Step::Specks => VertexState {
                shader: SHADER,
                shader_defs: defs.clone(),
                entry_point: Some("speck".into()),
                ..default()
            },
            _ => self.vertex.clone(),
        };
        RenderPipelineDescriptor {
            label: Some(format!("medium {entry}").into()),
            layout: vec![
                of_view.main_layout,
                of_view.binding_array_layout,
                layout(multisampled, key.shafts),
            ],
            vertex,
            fragment: Some(FragmentState {
                shader: SHADER,
                shader_defs: defs,
                entry_point: Some(entry.into()),
                targets: vec![Some(ColorTargetState {
                    format: key.format,
                    blend,
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            multisample: MultisampleState {
                count: key.samples,
                ..default()
            },
            ..default()
        }
    }
}

/// Everything to draw the medium of one camera with.
#[derive(Component)]
struct Drawn {
    march: Option<March>,
    dim: CachedRenderPipelineId,
    scatter: CachedRenderPipelineId,
    specks: Option<(CachedRenderPipelineId, u32)>,
    group: BindGroup,
}

/// Light gathered on the way through the medium, at half the size.
struct March {
    gather: CachedRenderPipelineId,
    soften: CachedRenderPipelineId,
    gathered: TextureView,
    softened: TextureView,
    /// Each step reads what the other one draws.
    gather_group: BindGroup,
    soften_group: BindGroup,
}

/// Let shaders read the depth of objects while something needs it.
fn readable_depth(mut cameras: Query<&mut Camera3d, With<Before>>) {
    for mut camera in &mut cameras {
        camera.depth_texture_usages.0 |= TextureUsages::TEXTURE_BINDING.bits();
    }
}

type View<'a> = (
    Entity,
    &'a Before,
    &'a ExtractedView,
    &'a ExtractedCamera,
    &'a ViewDepthStencilTexture,
    &'a Msaa,
    Option<&'a DepthOfField>,
);

/// Textures, values and programs for each camera that looks through a medium.
#[expect(clippy::too_many_arguments, reason = "systems name what they use")]
fn prepare(
    mut commands: Commands,
    views: Query<View>,
    keys: Res<ViewKeyCache>,
    engine: Res<MeshPipeline>,
    pipelines: Res<Pipelines>,
    mut made: ResMut<SpecializedRenderPipelines<Pipelines>>,
    cache: Res<PipelineCache>,
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    mut textures: ResMut<TextureCache>,
) {
    for (entity, before, view, camera, depth, msaa, lens) in &views {
        let depths = depth.attachment.depth_stencil_views().depth_only_view();
        let (Some(engine_key), Some(depths), Some(size)) = (
            keys.get(&view.retained_view_entity),
            depths,
            camera.physical_target_size,
        ) else {
            commands.entity(entity).remove::<Drawn>();
            continue;
        };
        let shafts = before.medium.shafts > 0.0;
        let of_view = MeshPipelineViewLayoutKey::from(*engine_key);
        let mut program = |step: Step| {
            let (format, samples) = match step {
                Step::March | Step::Soften => (GATHERED, 1),
                Step::Dim | Step::Scatter => (view.target_format, msaa.samples()),
                Step::Specks => (view.target_format, 1),
            };
            let key = Key {
                step,
                view: of_view,
                format,
                samples,
                shafts,
                surrounded: engine_key.contains(MeshPipelineKey::ENVIRONMENT_MAP),
                probes: engine.binding_arrays_are_usable,
                patterns: engine.clustered_decals_are_usable,
            };
            made.specialize(&cache, &pipelines, key)
        };
        let mut water = UniformBuffer::from(Water::of(before, lens, &view.clip_from_view));
        water.write_buffer(&device, &queue);
        let Some(water) = water.binding() else {
            continue;
        };
        let multisampled = msaa.samples() > 1;
        let layout = cache.get_bind_group_layout(&layout(multisampled, shafts));
        let group = |gathered: Option<&TextureView>| {
            let entries = DynamicBindGroupEntries::sequential((water.clone(), depths));
            let entries = match gathered {
                Some(gathered) => entries.extend_with_indices(((2, gathered),)),
                None => entries,
            };
            device.create_bind_group("medium", &layout, &entries)
        };
        let mut texture = |label| {
            let descriptor = TextureDescriptor {
                label: Some(label),
                size: size.map(|edge| edge.div_ceil(2)).to_extents(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: GATHERED,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            };
            textures.get(&device, descriptor).default_view
        };
        let march = shafts.then(|| {
            let (gathered, softened) = (texture("medium gathered"), texture("medium softened"));
            March {
                gather: program(Step::March),
                soften: program(Step::Soften),
                gather_group: group(Some(&softened)),
                soften_group: group(Some(&gathered)),
                gathered,
                softened,
            }
        });
        let specks = match before.specks() {
            0 => None,
            count => Some((program(Step::Specks), count)),
        };
        commands.entity(entity).insert(Drawn {
            dim: program(Step::Dim),
            scatter: program(Step::Scatter),
            specks,
            group: group(march.as_ref().map(|march| &march.softened)),
            march,
        });
    }
}

type Shown<'a> = (
    &'a ExtractedCamera,
    &'a ViewTarget,
    &'a MeshViewBindGroup,
    &'a Drawn,
    // Others may have been drawn in frames before.
    &'a Before,
);

/// Take light away from what is there and add that of the medium.
fn draw_medium(
    view: ViewQuery<Option<Shown>>,
    cache: Res<PipelineCache>,
    mut context: RenderContext,
) {
    let Some((camera, target, of_view, drawn, _)) = view.into_inner() else {
        return;
    };
    let program = |id| cache.get_render_pipeline(id);
    let (Some(dim), Some(scatter)) = (program(drawn.dim), program(drawn.scatter)) else {
        return;
    };
    let marched = match &drawn.march {
        Some(march) => match (program(march.gather), program(march.soften)) {
            (Some(gather), Some(soften)) => Some((march, gather, soften)),
            _ => return,
        },
        None => None,
    };
    let diagnostics = context.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(context.command_encoder(), "medium");
    if let Some((march, gather, soften)) = marched {
        let steps = [
            (gather, &march.gather_group, &march.gathered),
            (soften, &march.soften_group, &march.softened),
        ];
        for (program, group, to) in steps {
            let mut pass = context.begin_tracked_render_pass(RenderPassDescriptor {
                label: Some("medium light"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: to,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                ..default()
            });
            pass.set_render_pipeline(program);
            pass.set_bind_group(0, &of_view.main, &of_view.main_offsets);
            pass.set_bind_group(1, &of_view.binding_array, &[]);
            pass.set_bind_group(2, group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
    {
        let mut pass = context.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("medium"),
            color_attachments: &[Some(target.get_color_attachment())],
            ..default()
        });
        if let Some(viewport) = &camera.viewport {
            pass.set_camera_viewport(viewport);
        }
        pass.set_bind_group(0, &of_view.main, &of_view.main_offsets);
        pass.set_bind_group(1, &of_view.binding_array, &[]);
        pass.set_bind_group(2, &drawn.group, &[]);
        for program in [dim, scatter] {
            pass.set_render_pipeline(program);
            pass.draw(0..3, 0..1);
        }
    }
    span.end(context.command_encoder());
}

/// Draw particles into the finished picture, still in linear light.
fn draw_specks(
    view: ViewQuery<Option<Shown>>,
    cache: Res<PipelineCache>,
    mut context: RenderContext,
) {
    let Some((camera, target, of_view, drawn, _)) = view.into_inner() else {
        return;
    };
    let Some((program, count)) = drawn.specks else {
        return;
    };
    let Some(program) = cache.get_render_pipeline(program) else {
        return;
    };
    let diagnostics = context.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let span = diagnostics.time_span(context.command_encoder(), "medium_specks");
    {
        let mut pass = context.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("medium specks"),
            color_attachments: &[Some(target.get_unsampled_color_attachment())],
            ..default()
        });
        if let Some(viewport) = &camera.viewport {
            pass.set_camera_viewport(viewport);
        }
        pass.set_render_pipeline(program);
        pass.set_bind_group(0, &of_view.main, &of_view.main_offsets);
        pass.set_bind_group(1, &of_view.binding_array, &[]);
        pass.set_bind_group(2, &drawn.group, &[]);
        pass.draw(0..6, 0..count);
    }
    span.end(context.command_encoder());
}
