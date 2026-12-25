//! Makes the maps that the shaders look into, from depth that the engine drew.
//!
//! The materials' bindings are the engine's. One of them holds its two small tables for
//! the look of area lights. While area lights have shadows, a larger texture takes its
//! place, with the tables in a corner and the maps in further layers.

use super::{Draw, Kept, NEAR, POINTS, Seen, Work, engine};
use bevy::asset::{embedded_asset, uuid_handle};
use bevy::camera::primitives::CUBE_MAP_FACES;
use bevy::core_pipeline::schedule::RootNonCameraView;
use bevy::core_pipeline::{Core3d, Core3dSystems};
use bevy::ecs::schedule::ScheduleLabel;
use bevy::image::ToExtents;
use bevy::pbr::{
    AreaLightLuts, GlobalClusterableObjectMeta, LightEntity, ViewShadowBindings, prepare_lights,
};
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::diagnostic::RecordDiagnostics;
use bevy::render::extract_resource::ExtractResourcePlugin;
use bevy::render::render_asset::RenderAssets;
use bevy::render::render_resource::binding_types::{
    texture_2d, texture_2d_array, texture_storage_2d, uniform_buffer,
};
use bevy::render::render_resource::*;
use bevy::render::renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery};
use bevy::render::sync_world::{MainEntity, MainEntityHashMap};
use bevy::render::texture::GpuImage;
use bevy::render::view::RenderExtractedShadowMapVisibleEntities;
use bevy::render::{GpuResourceAppExt, Render, RenderApp, RenderStartup, RenderSystems};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const SHADER: &str = "embedded://pentimento_scene/look/area_shadows/shaders/unfold.wesl";
/// Texels along the side of a map, about a tenth of a degree each.
const EDGE: u32 = 1024;
/// The smallest version of a map has two texels a side.
const LEVELS: u32 = EDGE.ilog2();
/// Layers that hold the engine's tables. The first one also has the entries of lights.
const TABLES: u32 = 2;
/// Row of the entries, which the shader knows too.
const ENTRIES: u32 = 128;
/// Lights whose arriving light shares a layer. Each has half as many texels a side.
const LIGHTS_PER_LAYER: u32 = 4;
/// Rays to a light from each texel of its arriving light, and most for one point.
const RAYS: u32 = 64;
const MOST_RAYS: u32 = 8;
const FORMAT: TextureFormat = TextureFormat::Rgba16Float;
const RESOLVE: Handle<Shader> = uuid_handle!("b0e1c0c2-8b0f-4c55-9a43-6c8f9a0d7e21");
const MAPS: Handle<Image> = uuid_handle!("7c1c9e0a-54d2-4f7e-9d0e-5f3a1d2b8c64");

pub(super) struct MapsPlugin;

impl Plugin for MapsPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "shaders/unfold.wesl");
        app.world_mut()
            .resource_mut::<Assets<Shader>>()
            .insert(&RESOLVE, engine::resolve())
            .expect("the handle is a fixed one");
        let ready = Ready::default();
        app.insert_resource(ready.clone())
            .add_plugins(ExtractResourcePlugin::<Work>::default());
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render
            .insert_resource(ready)
            .init_resource::<Sides>()
            // Textures belong to a device that may be lost and replaced.
            .add_systems(RenderStartup, forget)
            .add_systems(
                Render,
                (
                    choose_sides
                        .after(prepare_lights)
                        .in_set(RenderSystems::CreateViews),
                    prepare.in_set(RenderSystems::PrepareResources),
                    report.in_set(RenderSystems::Cleanup),
                ),
            )
            .add_systems(
                Core3d,
                draw.in_set(Core3dSystems::Prepass)
                    .before(Core3dSystems::MainPass),
            );
    }

    fn finish(&self, app: &mut App) {
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.init_gpu_resource::<Pipelines>();
        }
    }
}

/// Whether the renderer has all of its programs. It leaves out what it cannot draw yet.
#[derive(Resource, Clone, Default)]
pub(super) struct Ready(Arc<AtomicBool>);

impl Ready {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

fn report(ready: Res<Ready>, pipelines: Res<PipelineCache>, maps: Option<Res<Maps>>) {
    let drawn = maps.is_some_and(|maps| maps.usable);
    let waiting = pipelines.waiting_pipelines().next().is_some();
    ready.0.store(drawn && !waiting, Ordering::Relaxed);
}

/// The texture and what is done with it in this frame.
#[derive(Resource)]
struct Maps {
    /// The engine's own tables.
    tables: Handle<Image>,
    texture: Texture,
    /// Layers of depth, and lights that share them.
    shared: (u32, u32),
    tables_copied: bool,
    /// Whether anything can be drawn into it yet.
    usable: bool,
    /// Layers that were drawn since the texture was made.
    drawn: Vec<bool>,
    entries: Vec<[u32; 4]>,
    steps: Vec<Step>,
}

/// One run of a program for every texel of a side.
struct Step {
    pipeline: CachedComputePipelineId,
    group: BindGroup,
    edge: u32,
}

fn forget(mut commands: Commands, maps: Option<Res<Maps>>, mut tables: ResMut<AreaLightLuts>) {
    if let Some(maps) = maps {
        tables.image = maps.tables.clone();
        commands.remove_resource::<Maps>();
    }
}

/// Which sides of the depth cube around each point are drawn, one bit each.
#[derive(Resource, Default)]
struct Sides([u32; POINTS]);

#[derive(ShaderType)]
struct DrawUniform {
    world_from_light: Mat3,
    side_from_world: [Mat3; 6],
    cubes: UVec4,
    sides: UVec4,
    near: f32,
}

#[derive(ShaderType)]
struct ResolveUniform {
    sides: Vec2,
    points: u32,
    rays: u32,
    views: u32,
    corner: UVec2,
}

#[derive(Resource)]
struct Pipelines {
    resolve_layout: BindGroupLayoutDescriptor,
    resolve: CachedComputePipelineId,
    unfold_layout: BindGroupLayoutDescriptor,
    copy_layout: BindGroupLayoutDescriptor,
    unfold: CachedComputePipelineId,
    shrink: CachedComputePipelineId,
    copy_table: CachedComputePipelineId,
}

impl FromWorld for Pipelines {
    fn from_world(world: &mut World) -> Self {
        let after = || texture_storage_2d(FORMAT, StorageTextureAccess::WriteOnly);
        let unfold_layout = BindGroupLayoutDescriptor::new(
            "area_shadow_unfold_layout",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::COMPUTE,
                (
                    (0, uniform_buffer::<DrawUniform>(false)),
                    (1, texture_2d_array(TextureSampleType::Depth)),
                    (3, after()),
                ),
            ),
        );
        let copy_layout = BindGroupLayoutDescriptor::new(
            "area_shadow_copy_layout",
            &BindGroupLayoutEntries::with_indices(
                ShaderStages::COMPUTE,
                (
                    (
                        2,
                        texture_2d(TextureSampleType::Float { filterable: false }),
                    ),
                    (3, after()),
                ),
            ),
        );
        let resolve_layout = BindGroupLayoutDescriptor::new(
            "area_shadow_resolve_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<ResolveUniform>(false),
                    texture_2d_array(TextureSampleType::Float { filterable: false }),
                    after(),
                ),
            ),
        );
        let shader: Handle<Shader> = world.resource::<AssetServer>().load(SHADER);
        let cache = world.resource::<PipelineCache>();
        let pipeline =
            |name: &'static str, layout: &BindGroupLayoutDescriptor, shader: &Handle<Shader>| {
                cache.queue_compute_pipeline(ComputePipelineDescriptor {
                    label: Some(format!("area_shadow_{name}").into()),
                    layout: vec![layout.clone()],
                    shader: shader.clone(),
                    entry_point: Some(name.into()),
                    ..default()
                })
            };
        Self {
            unfold: pipeline("unfold", &unfold_layout, &shader),
            shrink: pipeline("shrink", &copy_layout, &shader),
            copy_table: pipeline("copy_table", &copy_layout, &shader),
            resolve: pipeline("resolve_light", &resolve_layout, &RESOLVE),
            resolve_layout,
            unfold_layout,
            copy_layout,
        }
    }
}

/// Leave out sides of a depth cube that see nothing or lie behind the light.
fn choose_sides(
    mut commands: Commands,
    work: Res<Work>,
    mut sides: ResMut<Sides>,
    views: Query<(Entity, &LightEntity, Has<RootNonCameraView>)>,
    eyes: Query<(&MainEntity, &RenderExtractedShadowMapVisibleEntities)>,
) {
    sides.0 = default();
    let Some(draw) = &work.draw else {
        return;
    };
    let forward = draw.axes.z_axis;
    for (view, light, drawn) in &views {
        let LightEntity::Point {
            light_entity,
            face_index,
        } = light
        else {
            continue;
        };
        let Ok((eye, visible)) = eyes.get(*light_entity) else {
            continue;
        };
        let Some(index) = draw.eyes.iter().position(|e| *e == eye.id()) else {
            continue;
        };
        let target = CUBE_MAP_FACES[*face_index].target;
        // Its widest direction leans out as far as the two other axes together.
        let reach = forward.dot(target) + (forward.abs() - (forward * target).abs()).element_sum();
        let seen = visible
            .subviews
            .iter()
            .filter(|(view, _)| view.subview_index == *face_index as u32)
            .flat_map(|(_, seen)| seen.classes.values())
            .any(|class| !class.entities.is_empty());
        let wanted = seen && reach > 0.0;
        if wanted {
            sides.0[index] |= 1 << face_index;
        }
        match (wanted, drawn) {
            (true, false) => {
                commands
                    .entity(view)
                    .insert(RootNonCameraView(Core3d.intern()));
            }
            (false, true) => {
                commands.entity(view).remove::<RootNonCameraView>();
            }
            _ => {}
        }
    }
}

fn view(texture: &Texture, layer: u32, level: u32) -> TextureView {
    texture.create_view(&TextureViewDescriptor {
        label: Some("area_shadow_layer"),
        dimension: Some(TextureViewDimension::D2),
        base_array_layer: layer,
        array_layer_count: Some(1),
        base_mip_level: level,
        mip_level_count: Some(1),
        ..default()
    })
}

/// The texture that takes the place of the engine's tables.
fn maps_image(device: &RenderDevice, layers: u32, tables: &GpuImage) -> GpuImage {
    let mut size = UVec2::splat(EDGE).to_extents();
    size.depth_or_array_layers = layers;
    let descriptor = TextureDescriptor {
        label: Some("area_shadow_maps"),
        size,
        mip_level_count: LEVELS,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: FORMAT,
        usage: TextureUsages::TEXTURE_BINDING
            | TextureUsages::STORAGE_BINDING
            | TextureUsages::COPY_SRC
            | TextureUsages::COPY_DST,
        view_formats: &[] as &'static [TextureFormat],
    };
    let texture = device.create_texture(&descriptor);
    GpuImage {
        texture_view: texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        }),
        texture,
        sampler: tables.sampler.clone(),
        texture_descriptor: descriptor,
        texture_view_descriptor: None,
        had_data: false,
    }
}

/// A small whole number as a number of 16 bits, which can hold it exactly.
fn half(value: u32) -> u16 {
    debug_assert!(value <= 2048);
    match value.checked_ilog2() {
        None => 0,
        Some(power) => (((power + 15) << 10) | (((value << 10) >> power) & 0x3ff)) as u16,
    }
}

#[expect(clippy::too_many_arguments, reason = "systems name what they use")]
fn prepare(
    mut commands: Commands,
    work: Res<Work>,
    maps: Option<ResMut<Maps>>,
    pipelines: Res<Pipelines>,
    cache: Res<PipelineCache>,
    (device, queue): (Res<RenderDevice>, Res<RenderQueue>),
    mut images: ResMut<RenderAssets<GpuImage>>,
    mut tables: ResMut<AreaLightLuts>,
    clustered: Res<GlobalClusterableObjectMeta>,
    lights: Query<(Entity, &'static MainEntity)>,
    depths: Query<&'static ViewShadowBindings>,
    sides: Res<Sides>,
) {
    if work.layers == 0 {
        if let Some(maps) = maps {
            tables.image = maps.tables.clone();
            images.remove(&MAPS);
            commands.remove_resource::<Maps>();
        }
        return;
    }
    let shared = (work.layers, work.slots);
    let mut other = None;
    let maps = match maps {
        Some(maps) if maps.shared == shared => maps.into_inner(),
        old => {
            // Until it has the tables, the engine's are used.
            let layers = arriving(work.layers, work.slots - 1) + 1;
            let own = old
                .as_ref()
                .map_or_else(|| tables.image.clone(), |old| old.tables.clone());
            let Some(engine) = images.get(&own) else {
                return;
            };
            let image = maps_image(&device, layers, engine);
            tables.image = own.clone();
            let texture = image.texture.clone();
            images.insert(&MAPS, image);
            let mut drawn = vec![false; work.layers as usize];
            if let Some(old) = &old {
                keep(old, &texture, &work, &mut drawn, (&device, &queue));
            }
            other.insert(Maps {
                tables: own,
                texture,
                shared,
                tables_copied: false,
                usable: false,
                drawn,
                entries: Vec::new(),
                steps: Vec::new(),
            })
        }
    };
    let context = Context {
        work: &work,
        pipelines: &pipelines,
        cache: &cache,
        device: &device,
        queue: &queue,
        images: &images,
        clustered: &clustered,
        lights: &lights,
        depths: &depths,
        sides: &sides,
    };
    maps.steps.clear();
    maps.usable = context.fill(maps).is_some();
    if maps.tables_copied {
        tables.image = MAPS;
    }
    if let Some(maps) = other {
        commands.insert_resource(maps);
    }
}

/// Layer with the arriving light of a light.
fn arriving(layers: u32, slot: u32) -> u32 {
    TABLES + layers + slot / LIGHTS_PER_LAYER
}

/// Left upper texel of a light's part in that layer.
fn corner(slot: u32) -> UVec2 {
    let part = slot % LIGHTS_PER_LAYER;
    UVec2::new(part % 2, part / 2) * EDGE / 2
}

/// Take shadows along from the texture that was in use until now.
fn keep(
    old: &Maps,
    texture: &Texture,
    work: &Work,
    drawn: &mut [bool],
    (device, queue): (&RenderDevice, &RenderQueue),
) {
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("area_shadow_keep"),
    });
    let mut copy = |from: (u32, UVec2), to: (u32, UVec2), level: u32, edge: u32| {
        let part = |texture, (z, UVec2 { x, y })| TexelCopyTextureInfo {
            texture,
            mip_level: level,
            origin: Origin3d { x, y, z },
            aspect: TextureAspect::All,
        };
        let size = UVec2::splat(edge).to_extents();
        encoder.copy_texture_to_texture(part(&old.texture, from), part(texture, to), size);
    };
    for Kept { from, to, layers } in &work.kept {
        for i in 0..*layers {
            let (before, after) = (from.layer + i, to.layer + i);
            // A renderer that was replaced meanwhile has nothing to keep.
            if !old.drawn.get(before as usize).is_some_and(|drawn| *drawn) {
                continue;
            }
            drawn[after as usize] = true;
            for level in 0..LEVELS {
                let (before, after) = (TABLES + before, TABLES + after);
                let corner = UVec2::ZERO;
                copy((before, corner), (after, corner), level, EDGE >> level);
            }
        }
        let before = arriving(old.shared.0, from.slot);
        let after = arriving(work.layers, to.slot);
        let (before, after) = ((before, corner(from.slot)), (after, corner(to.slot)));
        copy(before, after, 0, EDGE / 2);
    }
    queue.submit([encoder.finish()]);
}

/// What the steps of a frame are made from.
struct Context<'a, 'w, 's> {
    work: &'a Work,
    pipelines: &'a Pipelines,
    cache: &'a PipelineCache,
    device: &'a RenderDevice,
    queue: &'a RenderQueue,
    images: &'a RenderAssets<GpuImage>,
    clustered: &'a GlobalClusterableObjectMeta,
    lights: &'a Query<'w, 's, (Entity, &'static MainEntity)>,
    depths: &'a Query<'w, 's, &'static ViewShadowBindings>,
    sides: &'a Sides,
}

impl Context<'_, '_, '_> {
    /// List the steps of this frame. There are none if something is not there yet.
    fn fill(&self, maps: &mut Maps) -> Option<()> {
        let programs = self.pipelines;
        for id in [
            programs.unfold,
            programs.shrink,
            programs.copy_table,
            programs.resolve,
        ] {
            self.cache.get_compute_pipeline(id)?;
        }
        if !maps.tables_copied {
            self.copy_tables(maps)?;
            maps.tables_copied = true;
        }
        let known = self.lights.iter().map(|(entity, main)| (*main, entity));
        let known: MainEntityHashMap<Entity> = known.collect();
        let index = |light: Entity| {
            let light = known.get(&MainEntity::from(light))?;
            self.clustered.entity_to_index.get(light).copied()
        };
        if let Some(draw) = &self.work.draw {
            let eyes = draw.eyes.iter();
            let cubes: Option<Vec<u32>> = eyes.map(|e| Some(index(*e)? as u32 * 6)).collect();
            self.unfold(maps, draw, &cubes?)?;
            maps.drawn[draw.layer as usize] = true;
            if let Some(light) = draw.seen.and_then(|index| self.work.lights.get(index)) {
                self.resolve(maps, draw, light)?;
            }
        }
        // Entries follow the engine's order of the lights, which changes at any time.
        let mut entries = vec![[0; 4]; maps.entries.len()];
        for light in &self.work.lights {
            let Some(index) = index(light.light).filter(|i| *i < EDGE as usize) else {
                continue;
            };
            let mut own = (light.layer..).take(light.points as usize / POINTS);
            if own.any(|layer| !maps.drawn[layer as usize]) {
                continue;
            }
            entries.resize(entries.len().max(index + 1), [0; 4]);
            let part = light.slot % LIGHTS_PER_LAYER;
            entries[index] = [
                light.layer + TABLES,
                light.points,
                arriving(self.work.layers, light.slot),
                part,
            ];
        }
        if entries != maps.entries {
            write_entries(self.queue, &maps.texture, &entries);
            maps.entries = entries;
        }
        Some(())
    }

    fn copy(&self, from: &TextureView, to: &TextureView) -> BindGroup {
        self.device.create_bind_group(
            "area_shadow_copy",
            &self
                .cache
                .get_bind_group_layout(&self.pipelines.copy_layout),
            &BindGroupEntries::with_indices(((2, from), (3, to))),
        )
    }

    fn copy_tables(&self, maps: &mut Maps) -> Option<()> {
        let engine = self.images.get(&maps.tables)?;
        for layer in 0..TABLES {
            let from = view(&engine.texture, layer, 0);
            maps.steps.push(Step {
                pipeline: self.pipelines.copy_table,
                group: self.copy(&from, &view(&maps.texture, layer, 0)),
                edge: engine.texture.width(),
            });
        }
        Some(())
    }

    fn resolve(&self, maps: &mut Maps, draw: &Draw, light: &Seen) -> Option<()> {
        let mut uniform = UniformBuffer::from(ResolveUniform {
            sides: draw.sides,
            points: light.points,
            rays: (RAYS / light.points).clamp(3, MOST_RAYS),
            views: match draw.moving {
                true => 2,
                false => POINTS as u32,
            },
            corner: corner(light.slot),
        });
        uniform.write_buffer(self.device, self.queue);
        let seen = maps.texture.create_view(&TextureViewDescriptor {
            label: Some("area_shadow_light"),
            dimension: Some(TextureViewDimension::D2Array),
            base_array_layer: TABLES + light.layer,
            array_layer_count: Some(light.points / POINTS as u32),
            ..default()
        });
        let after = view(&maps.texture, arriving(self.work.layers, light.slot), 0);
        maps.steps.push(Step {
            pipeline: self.pipelines.resolve,
            group: self.device.create_bind_group(
                "area_shadow_resolve",
                &self
                    .cache
                    .get_bind_group_layout(&self.pipelines.resolve_layout),
                &BindGroupEntries::sequential((uniform.binding()?, &seen, &after)),
            ),
            edge: EDGE / 2,
        });
        Some(())
    }

    fn unfold(&self, maps: &mut Maps, draw: &Draw, cubes: &[u32]) -> Option<()> {
        let side_from_world = CUBE_MAP_FACES.map(|side| {
            let turned = Transform::IDENTITY.looking_at(side.target, side.up);
            Mat3::from_quat(turned.rotation.inverse())
        });
        let mut uniform = UniformBuffer::from(DrawUniform {
            world_from_light: draw.axes,
            side_from_world,
            cubes: UVec4::from_slice(cubes),
            sides: UVec4::from_array(self.sides.0),
            near: NEAR,
        });
        uniform.write_buffer(self.device, self.queue);
        let depths = self.depths.iter().next()?;
        let depths = depths
            .point_light_depth_texture
            .create_view(&TextureViewDescriptor {
                label: Some("area_shadow_depths"),
                dimension: Some(TextureViewDimension::D2Array),
                aspect: TextureAspect::DepthOnly,
                ..default()
            });
        let layer = draw.layer + TABLES;
        let views: Vec<TextureView> = (0..LEVELS)
            .map(|level| view(&maps.texture, layer, level))
            .collect();
        let layout = self
            .cache
            .get_bind_group_layout(&self.pipelines.unfold_layout);
        let entries = (uniform.binding()?, &depths, &views[0]);
        maps.steps.push(Step {
            pipeline: self.pipelines.unfold,
            group: self.device.create_bind_group(
                "area_shadow_unfold",
                &layout,
                &BindGroupEntries::with_indices(((0, entries.0), (1, entries.1), (3, entries.2))),
            ),
            edge: EDGE,
        });
        for (level, pair) in (1..).zip(views.windows(2)) {
            maps.steps.push(Step {
                pipeline: self.pipelines.shrink,
                group: self.copy(&pair[0], &pair[1]),
                edge: EDGE >> level,
            });
        }
        Some(())
    }
}

fn write_entries(queue: &RenderQueue, texture: &Texture, entries: &[[u32; 4]]) {
    let texels: Vec<[u16; 4]> = entries.iter().map(|entry| entry.map(half)).collect();
    queue.write_texture(
        TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: Origin3d {
                x: 0,
                y: ENTRIES,
                z: 0,
            },
            aspect: TextureAspect::All,
        },
        bytemuck::cast_slice(&texels),
        TexelCopyBufferLayout::default(),
        Extent3d {
            width: texels.len() as u32,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
}

/// Run the steps before the first camera draws. By then all depth is there.
fn draw(
    _camera: ViewQuery<&ExtractedCamera>,
    maps: Option<ResMut<Maps>>,
    cache: Res<PipelineCache>,
    mut context: RenderContext,
) {
    let Some(mut maps) = maps else {
        return;
    };
    let steps = std::mem::take(&mut maps.steps);
    if steps.is_empty() {
        return;
    }
    let diagnostics = context.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let encoder = context.command_encoder();
    let span = diagnostics.time_span(encoder, "area_shadow_maps");
    {
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("area_shadow_maps"),
            timestamp_writes: None,
        });
        for step in &steps {
            let Some(pipeline) = cache.get_compute_pipeline(step.pipeline) else {
                continue;
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &step.group, &[]);
            let groups = step.edge.div_ceil(8);
            pass.dispatch_workgroups(groups, groups, 1);
        }
    }
    span.end(encoder);
}

#[cfg(test)]
mod tests {
    use super::half;

    #[test]
    fn small_numbers_are_exact_with_16_bits() {
        let known = [(0, 0), (1, 0x3c00), (2, 0x4000), (3, 0x4200), (66, 0x5420)];
        for (value, bits) in known {
            assert_eq!(half(value), bits);
        }
    }
}
