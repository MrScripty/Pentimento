//! Draws the light that enters objects, before the scene is drawn.
//!
//! Each program is the one that the engine made for an object's material, lights and
//! camera, with other output. So whatever the engine or `area_shadows` knows about light
//! holds here too.

use super::{PicturePlanes, Scattering, engine};
use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::core_pipeline::core_3d::{CORE_3D_DEPTH_FORMAT, main_opaque_pass_3d};
use bevy::core_pipeline::{Core3d, Core3dSystems};
use bevy::ecs::entity::EntityHash;
use bevy::image::ToExtents;
use bevy::math::UVec2;
use bevy::pbr::{
    DrawMaterial, MeshPipeline, RenderMaterialInstances, RenderMeshInstances,
    ScreenSpaceTransmission, SpecializedMaterialPipelineCache, Transmissive3d,
    ViewTransmissionTexture,
};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_resource::ExtractResourcePlugin;
use bevy::render::mesh::RenderMesh;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_phase::{
    AddRenderCommand, CachedRenderPipelinePhaseItem, DrawFunctionId, DrawFunctions, PhaseItem,
    PhaseItemExtraIndex, SortedPhaseItem, SortedRenderPhasePlugin, ViewSortedRenderPhases,
    sort_phase_system,
};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, ViewQuery};
use bevy::render::sync_world::MainEntity;
use bevy::render::texture::{CachedTexture, TextureCache};
use bevy::render::view::{ExtractedView, RenderVisibleEntities, RetainedViewEntity};
use bevy::render::{
    Extract, ExtractSchedule, Render, RenderApp, RenderDebugFlags, RenderStartup, RenderSystems,
};
use bevy::shader::ShaderDefVal;
use indexmap::IndexMap;
use std::ops::Range;

const FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// What the scene does with light that is not part of the light itself. Normals from an
/// earlier pass are those of the side that is seen.
const LEFT_OUT: [&str; 7] = [
    "LOAD_PREPASS_NORMALS",
    "DISTANCE_FOG",
    "TONEMAP_IN_SHADER",
    "DEBAND_DITHER",
    "PREMULTIPLY_ALPHA",
    "OIT_ENABLED",
    "MATERIAL_OIT_ENABLED",
];
/// Darkness in corners is known only for the side that is seen.
const OCCLUSION: &str = "SCREEN_SPACE_AMBIENT_OCCLUSION";

pub(super) struct PassPlugin;

impl Plugin for PassPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            ExtractResourcePlugin::<Scattering>::default(),
            SortedRenderPhasePlugin::<Front, MeshPipeline>::new(RenderDebugFlags::default()),
            SortedRenderPhasePlugin::<Behind, MeshPipeline>::new(RenderDebugFlags::default()),
        ));
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render
            .init_resource::<Scattering>()
            .init_resource::<Programs>()
            .init_resource::<DrawFunctions<Front>>()
            .init_resource::<DrawFunctions<Behind>>()
            .add_render_command::<Front, DrawMaterial>()
            .add_render_command::<Behind, DrawMaterial>()
            // Programs belong to a device that may be lost and replaced.
            .add_systems(RenderStartup, forget)
            .add_systems(
                ExtractSchedule,
                (follow_cameras::<false>, follow_cameras::<true>),
            )
            .add_systems(
                Render,
                (
                    queue.in_set(RenderSystems::QueueMeshes),
                    sort_phase_system::<Front>.in_set(RenderSystems::PhaseSort),
                    sort_phase_system::<Behind>.in_set(RenderSystems::PhaseSort),
                    // Bevy installs a color-only texture for glass in
                    // PrepareResources. Extend that binding before it is read.
                    prepare.in_set(RenderSystems::PrepareResourcesFlush),
                ),
            )
            .add_systems(
                Core3d,
                draw.before(main_opaque_pass_3d)
                    .in_set(Core3dSystems::MainPass),
            );
    }
}

/// An object whose light is drawn. `FAR` is the side that is turned away.
struct Side<const FAR: bool> {
    entity: MainEntity,
    pipeline: CachedRenderPipelineId,
    draw_function: DrawFunctionId,
    batch_range: Range<u32>,
    extra_index: PhaseItemExtraIndex,
    indexed: bool,
}
type Front = Side<false>;
type Behind = Side<true>;

impl<const FAR: bool> PhaseItem for Side<FAR> {
    // There are few, and all differ.
    const AUTOMATIC_BATCHING: bool = false;

    fn entity(&self) -> Entity {
        Entity::PLACEHOLDER
    }
    fn main_entity(&self) -> MainEntity {
        self.entity
    }
    fn draw_function(&self) -> DrawFunctionId {
        self.draw_function
    }
    fn batch_range(&self) -> &Range<u32> {
        &self.batch_range
    }
    fn batch_range_mut(&mut self) -> &mut Range<u32> {
        &mut self.batch_range
    }
    fn extra_index(&self) -> PhaseItemExtraIndex {
        self.extra_index.clone()
    }
    fn batch_range_and_extra_index_mut(&mut self) -> (&mut Range<u32>, &mut PhaseItemExtraIndex) {
        (&mut self.batch_range, &mut self.extra_index)
    }
}

impl<const FAR: bool> SortedPhaseItem for Side<FAR> {
    type SortKey = CachedRenderPipelineId;

    fn sort_key(&self) -> Self::SortKey {
        self.pipeline
    }
    fn recalculate_sort_keys(
        _items: &mut IndexMap<(Entity, MainEntity), Self, EntityHash>,
        _view: &ExtractedView,
    ) {
    }
    fn indexed(&self) -> bool {
        self.indexed
    }
}

impl<const FAR: bool> CachedRenderPipelinePhaseItem for Side<FAR> {
    fn cached_pipeline(&self) -> CachedRenderPipelineId {
        self.pipeline
    }
}

fn follow_cameras<const FAR: bool>(
    mut phases: ResMut<ViewSortedRenderPhases<Side<FAR>>>,
    cameras: Extract<Query<(Entity, &Camera), With<Camera3d>>>,
) {
    let mut live = HashSet::new();
    for (entity, camera) in &cameras {
        if camera.is_active {
            let view = RetainedViewEntity::new(entity.into(), None, 0);
            phases.prepare_for_new_frame(view);
            live.insert(view);
        }
    }
    phases.retain(|view, _| live.contains(view));
}

/// The programs made from those of the scene, for each side.
#[derive(Resource, Default)]
struct Programs(HashMap<CachedRenderPipelineId, [CachedRenderPipelineId; 2]>);

/// How many programs of the scene were changed so far.
#[cfg(test)]
pub(super) fn made(render: &World) -> usize {
    render.resource::<Programs>().0.len()
}

fn forget(mut programs: ResMut<Programs>) {
    programs.0.clear();
}

impl Programs {
    /// `None` until the engine has the program of the scene.
    fn of(
        &mut self,
        cache: &PipelineCache,
        scene: CachedRenderPipelineId,
    ) -> Option<[CachedRenderPipelineId; 2]> {
        if let Some(known) = self.0.get(&scene) {
            return Some(*known);
        }
        if matches!(
            cache.get_render_pipeline_state(scene),
            CachedPipelineState::Queued
        ) {
            return None;
        }
        let own = cache.get_render_pipeline_descriptor(scene);
        let both = [false, true].map(|far| cache.queue_render_pipeline(program(own, far)));
        self.0.insert(scene, both);
        Some(both)
    }
}

fn is(def: &ShaderDefVal, name: &str) -> bool {
    let (ShaderDefVal::Bool(own, _) | ShaderDefVal::Int(own, _) | ShaderDefVal::UInt(own, _)) = def;
    own == name
}

/// A program of the scene, changed to draw the light that enters.
fn program(scene: &RenderPipelineDescriptor, far: bool) -> RenderPipelineDescriptor {
    let mut own = scene.clone();
    own.label = Some(match far {
        false => "scattered_light_pipeline".into(),
        true => "scattered_light_behind_pipeline".into(),
    });
    if let Some(fragment) = &mut own.fragment {
        let defs = &mut fragment.shader_defs;
        defs.retain(|def| {
            !LEFT_OUT.iter().any(|name| is(def, name)) && !(far && is(def, OCCLUSION))
        });
        defs.push(engine::LIGHT.into());
        if far {
            defs.push(engine::BACK.into());
        }
        fragment.targets = vec![Some(FORMAT.into())];
    }
    if far {
        own.primitive.cull_mode = match own.primitive.cull_mode {
            Some(Face::Front) => Some(Face::Back),
            Some(Face::Back) | None => Some(Face::Front),
        };
    }
    own.depth_stencil = Some(DepthStencilState {
        format: CORE_3D_DEPTH_FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(CompareFunction::GreaterEqual),
        stencil: StencilState::default(),
        bias: DepthBiasState::default(),
    });
    own.multisample = MultisampleState::default();
    own
}

/// Find the objects that scatter in each view.
#[allow(clippy::too_many_arguments)]
fn queue(
    scattering: Res<Scattering>,
    cache: Res<PipelineCache>,
    mut programs: ResMut<Programs>,
    scene: Res<SpecializedMaterialPipelineCache>,
    materials: Res<RenderMaterialInstances>,
    instances: Res<RenderMeshInstances>,
    meshes: Res<RenderAssets<RenderMesh>>,
    draw_functions: (Res<DrawFunctions<Front>>, Res<DrawFunctions<Behind>>),
    mut front: ResMut<ViewSortedRenderPhases<Front>>,
    mut behind: ResMut<ViewSortedRenderPhases<Behind>>,
    views: Query<(&ExtractedView, &RenderVisibleEntities)>,
) {
    if scattering.0.is_empty() {
        return;
    }
    let near_function = draw_functions.0.read().id::<DrawMaterial>();
    let far_function = draw_functions.1.read().id::<DrawMaterial>();
    for (view, visible) in &views {
        let id = view.retained_view_entity;
        let (Some(front), Some(behind)) = (front.get_mut(&id), behind.get_mut(&id)) else {
            continue;
        };
        let (Some(scene), Some(visible)) = (scene.get(&id), visible.get::<Mesh3d>()) else {
            continue;
        };
        for (_, &entity) in visible.iter_visible() {
            let material = materials.instances.get(&entity);
            let Some(&sides) = material.and_then(|m| scattering.0.get(&m.asset_id)) else {
                continue;
            };
            let mesh = instances.render_mesh_queue_data(entity);
            let mesh = mesh.and_then(|instance| meshes.get(instance.mesh_asset_id()));
            let own = scene.get(&entity).and_then(|&p| programs.of(&cache, p));
            let (Some(mesh), Some([near, far])) = (mesh, own) else {
                continue;
            };
            if sides.front {
                front.add_transient(Side {
                    entity,
                    pipeline: near,
                    draw_function: near_function,
                    batch_range: 0..1,
                    extra_index: PhaseItemExtraIndex::None,
                    indexed: mesh.indexed(),
                });
            }
            if sides.back {
                behind.add_transient(Side {
                    entity,
                    pipeline: far,
                    draw_function: far_function,
                    batch_range: 0..1,
                    extra_index: PhaseItemExtraIndex::None,
                    indexed: mesh.indexed(),
                });
            }
        }
    }
}

/// What the light is drawn to. Materials read the texture of the view, which nothing can
/// be drawn to while they are bound.
#[derive(Component)]
struct Targets {
    layout: Layout,
    front: Option<CachedTexture>,
    behind: Option<CachedTexture>,
    depth: CachedTexture,
    size: UVec2,
}

fn texture(
    label: &'static str,
    size: UVec2,
    format: TextureFormat,
    usage: TextureUsages,
) -> TextureDescriptor<'static> {
    TextureDescriptor {
        label: Some(label),
        size: size.to_extents(),
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    }
}

/// Make the textures of views in which something scatters.
#[allow(clippy::too_many_arguments)]
fn prepare(
    mut commands: Commands,
    device: Res<RenderDevice>,
    mut textures: ResMut<TextureCache>,
    front: Res<ViewSortedRenderPhases<Front>>,
    behind: Res<ViewSortedRenderPhases<Behind>>,
    mut sampler: Local<Option<Sampler>>,
    glass: Res<ViewSortedRenderPhases<Transmissive3d>>,
    views: Query<(
        Entity,
        &ExtractedView,
        &ExtractedCamera,
        Has<Targets>,
        Has<ViewTransmissionTexture>,
        &ScreenSpaceTransmission,
        Option<&PicturePlanes>,
    )>,
) {
    for (entity, view, camera, has_targets, has_texture, steps, report) in &views {
        let id = view.retained_view_entity;
        let near = front.get(&id).is_some_and(|phase| !phase.items.is_empty());
        let far = behind.get(&id).is_some_and(|phase| !phase.items.is_empty());
        let refracts =
            steps.steps > 0 && glass.get(&id).is_some_and(|phase| !phase.items.is_empty());
        let layout = camera
            .physical_target_size
            .filter(|_| near || far)
            .filter(|_| !refracts || view.target_format == FORMAT)
            .and_then(|size| {
                Layout::new(
                    size,
                    near,
                    far,
                    refracts,
                    device.limits().max_texture_dimension_2d,
                )
                .map(|layout| (layout, size))
            });
        if let Some(report) = report {
            let missing =
                (near || far) && camera.physical_target_size.is_some() && layout.is_none();
            report
                .0
                .store(missing, std::sync::atomic::Ordering::Relaxed);
        }
        let Some((layout, size)) = layout else {
            if has_targets {
                commands.entity(entity).remove::<Targets>();
            }
            // Keep Bevy's fresh color-only binding if glass remains.
            if has_texture && !refracts {
                commands.entity(entity).remove::<ViewTransmissionTexture>();
            }
            continue;
        };
        let target = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC;
        let depth = TextureUsages::RENDER_ATTACHMENT;
        let mut get = |descriptor| textures.get(&device, descriptor);
        let targets = Targets {
            layout,
            front: near.then(|| get(texture("scattered_light", size, FORMAT, target))),
            behind: far.then(|| get(texture("scattered_light_behind", size, FORMAT, target))),
            depth: get(texture(
                "scattered_light_depth",
                size,
                CORE_3D_DEPTH_FORMAT,
                depth,
            )),
            size,
        };
        let read = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
        let shared = get(texture("entered_light", layout.extent, FORMAT, read));
        let sampler = sampler.get_or_insert_with(|| {
            device.create_sampler(&SamplerDescriptor {
                label: Some("entered_light_sampler"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..default()
            })
        });
        commands.entity(entity).insert((
            targets,
            ViewTransmissionTexture {
                texture: shared.texture,
                view: shared.default_view,
                sampler: sampler.clone(),
            },
        ));
    }
}

/// A single binding keeps screen color and the two illumination passes
/// separate. Each plane occupies a complete frame. Bevy copies color to
/// the origin after opaque rendering and before each glass layer. The low
/// four bits of the width describe the other planes to `light.wesl`.
#[derive(Clone, Copy, Debug)]
struct Layout {
    extent: UVec2,
    stride: UVec2,
    first: u32,
    near: u32,
}

impl Layout {
    fn new(size: UVec2, near: bool, far: bool, glass: bool, limit: u32) -> Option<Self> {
        let flags = u32::from(near) | u32::from(far) << 1 | u32::from(glass) << 2;
        let count = flags.count_ones();
        let width = size.x.next_multiple_of(16);
        let common = Self {
            first: u32::from(glass),
            near: u32::from(near),
            extent: UVec2::ZERO,
            stride: UVec2::ZERO,
        };
        if width + flags <= limit && size.y <= limit / count {
            return Some(Self {
                extent: UVec2::new(width + flags, size.y * count),
                stride: UVec2::Y * size.y,
                ..common
            });
        }
        if width * count + flags + 8 <= limit && size.y <= limit {
            return Some(Self {
                extent: UVec2::new(width * count + flags + 8, size.y),
                stride: UVec2::X * width,
                ..common
            });
        }
        None
    }
    fn offset(self, back: bool) -> UVec2 {
        self.stride * (self.first + if back { self.near } else { 0 })
    }
}

fn draw(
    world: &World,
    view: ViewQuery<(
        &ExtractedCamera,
        &ExtractedView,
        &Targets,
        &ViewTransmissionTexture,
        Option<&MainPassResolutionOverride>,
    )>,
    front: Res<ViewSortedRenderPhases<Front>>,
    behind: Res<ViewSortedRenderPhases<Behind>>,
    mut ctx: RenderContext,
) {
    let view_entity = view.entity();
    let (camera, extracted, targets, shared, smaller) = view.into_inner();
    let id = extracted.retained_view_entity;
    let viewport = Viewport::from_viewport_and_override(camera.viewport.as_ref(), smaller);
    let sides = [targets.front.as_ref(), targets.behind.as_ref()];
    for (half, target) in (0..).zip(sides) {
        let Some(target) = target else { continue };
        let diagnostics = ctx.diagnostic_recorder();
        let diagnostics = diagnostics.as_deref();
        let mut pass = ctx.begin_tracked_render_pass(RenderPassDescriptor {
            label: Some("scattered_light"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: &target.default_view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(default()),
                    store: StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &targets.depth.default_view,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(0.0),
                    store: StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        let name = ["scattered_light", "scattered_light_behind"][half as usize];
        let span = diagnostics.pass_span(&mut pass, name);
        if let Some(viewport) = &viewport {
            pass.set_camera_viewport(viewport);
        }
        let done = match half {
            0 => front
                .get(&id)
                .map(|p| p.render(&mut pass, world, view_entity)),
            _ => behind
                .get(&id)
                .map(|p| p.render(&mut pass, world, view_entity)),
        };
        if let Some(Err(problem)) = done {
            error!("Light below surfaces could not be drawn: {problem:?}");
        }
        span.end(&mut pass);
        drop(pass);
        let mut place = shared.texture.as_image_copy();
        let at = targets.layout.offset(half == 1);
        place.origin.x = at.x;
        place.origin.y = at.y;
        ctx.command_encoder().copy_texture_to_texture(
            target.texture.as_image_copy(),
            place,
            targets.size.to_extents(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_and_light_planes_never_overlap() {
        for flags in 1..8u32 {
            let (near, far, glass) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
            if !(near || far) {
                continue;
            }
            for size in [UVec2::new(801, 510), UVec2::new(255, 1737)] {
                let layout = Layout::new(size, near, far, glass, 2048).unwrap();
                assert!(layout.extent.max_element() <= 2048);
                assert_eq!(layout.extent.x & 7, flags);
                let mut occupied = Vec::new();
                if glass {
                    occupied.push(UVec2::ZERO);
                }
                if near {
                    occupied.push(layout.offset(false));
                }
                if far {
                    occupied.push(layout.offset(true));
                }
                for (i, at) in occupied.iter().enumerate() {
                    assert!((*at + size).cmple(layout.extent).all());
                    assert!(!occupied[..i].contains(at));
                }
            }
        }
        assert!(Layout::new(UVec2::splat(2048), true, true, true, 2048).is_none());
    }

    #[test]
    fn a_program_of_the_scene_draws_light_from_either_side() {
        let mut scene = RenderPipelineDescriptor::default();
        scene.primitive.cull_mode = Some(Face::Back);
        scene.multisample.count = 4;
        scene.fragment = Some(FragmentState {
            shader_defs: vec![
                "RELIEF_MAPPING".into(),
                OCCLUSION.into(),
                LEFT_OUT[2].into(),
            ],
            ..default()
        });
        for (far, face, defs) in [
            (
                false,
                Face::Back,
                vec!["RELIEF_MAPPING", OCCLUSION, engine::LIGHT],
            ),
            (
                true,
                Face::Front,
                vec!["RELIEF_MAPPING", engine::LIGHT, engine::BACK],
            ),
        ] {
            let own = program(&scene, far);
            assert_eq!(own.primitive.cull_mode, Some(face));
            assert_eq!(own.multisample.count, 1);
            let expected: Vec<ShaderDefVal> = defs.into_iter().map(Into::into).collect();
            assert_eq!(own.fragment.unwrap().shader_defs, expected);
        }
    }
}
