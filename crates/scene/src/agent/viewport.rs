//! A single offscreen editor for one camera capture. No window event loop,
//! process logger, signal handler or graphics state enters the agent session.
use super::*;
use bevy::camera::{RenderTarget, ShadowLodOrigin};
use bevy::render::RenderPlugin;
use bevy::render::render_resource::TextureFormat;
use bevy::render::renderer::{
    RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue,
};
use bevy::render::settings::{RenderCreation, WgpuSettings};
use bevy::tasks::block_on;
use pentimento_ipc::{PictureRequest, Renderer};
use std::time::{Duration, Instant};

fn target(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    camera: Single<Entity, With<crate::MainCamera>>,
) {
    let preview = Image::new_target_texture(128, 128, TextureFormat::Rgba8UnormSrgb, None);
    commands.entity(*camera).insert((
        ShadowLodOrigin,
        RenderTarget::Image(images.add(preview).into()),
    ));
}

// The automatically selected Bevy device aborts setup with a panic if
// there is no adapter. An agent on a CPU machine needs a normal reply.
fn renderer() -> Result<RenderCreation, Failure> {
    let settings = WgpuSettings::default();
    let backends = settings
        .backends
        .ok_or_else(|| unavailable("No graphics backend is enabled."))?;
    let mut options = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    options.backends = backends;
    options.backend_options.dx12.shader_compiler = settings.dx12_shader_compiler;
    let instance = wgpu::Instance::new(options);
    let adapter = if let Ok(name) = std::env::var("WGPU_ADAPTER_NAME") {
        let wanted = name.to_lowercase();
        block_on(instance.enumerate_adapters(backends))
            .into_iter()
            .find(|a| a.get_info().name.to_lowercase().contains(&wanted))
            .ok_or_else(|| unavailable(format!("No graphics adapter matches {name}.")))?
    } else {
        block_on(
            instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: settings.power_preference,
                force_fallback_adapter: std::env::var("WGPU_FORCE_FALLBACK_ADAPTER")
                    .map_or(settings.force_fallback_adapter, |v| {
                        !matches!(v.as_str(), "" | "0" | "false")
                    }),
                ..default()
            }),
        )
        .map_err(unavailable)?
    };
    let info = adapter.get_info();
    // Match the editor's adapter limits. Request only stable features. The
    // readback path stages data instead of mapping GPU buffers in place.
    let mut features = adapter.features() - wgpu::Features::all_experimental_mask();
    if info.device_type == wgpu::DeviceType::DiscreteGpu {
        features.remove(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
    }
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: features,
        required_limits: adapter.limits(),
        memory_hints: settings.memory_hints,
        ..default()
    }))
    .map_err(unavailable)?;
    Ok(RenderCreation::manual(
        RenderDevice::from(device),
        RenderQueue::new(queue),
        RenderAdapterInfo::new(info),
        RenderAdapter::new(adapter),
        RenderInstance::new(instance),
    ))
}

fn offscreen() -> Result<App, Failure> {
    let render_creation = renderer()?;
    let mut app = App::new();
    crate::offscreen::graphics(
        &mut app,
        RenderPlugin {
            render_creation,
            synchronous_pipeline_compilation: true,
            ..default()
        },
    )
    .add_plugins(crate::ScenePlugin)
    .add_systems(PostStartup, target);
    app.finish();
    app.cleanup();
    app.update();
    Ok(app)
}

fn unavailable(reason: impl std::fmt::Display) -> Failure {
    Failure::new(
        Code::RendererUnavailable,
        format!(
            "Cannot draw an offscreen viewport. {reason} Use render_project for a CPU picture."
        ),
    )
}

// A driver failure during a frame can unwind through the render graph.
// Only transient graphics state crosses this boundary. The authoritative
// document, callbacks and file publication stay outside it.
fn device<T>(operation: impl FnOnce() -> T) -> Result<T, Failure> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(operation)).map_err(|error| {
        let reason = error
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| error.downcast_ref::<&str>().copied())
            .unwrap_or("Graphics initialization or rendering failed.");
        unavailable(reason)
    })
}

pub(super) fn draw(
    scene: &ProjectDocument,
    path: &Path,
    width: Option<u32>,
    height: Option<u32>,
    transparent: Option<bool>,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Vec<u8>, Failure> {
    let settings = scene
        .look
        .as_ref()
        .map(LookDocument::profile)
        .unwrap_or_default();
    let request = PictureRequest {
        path: path.to_string_lossy().into_owned(),
        width: width.unwrap_or(settings.width),
        height: height.unwrap_or(settings.height),
        transparent: transparent.unwrap_or(settings.transparent),
        replace: false,
    };
    if request.width == 0 || request.height == 0 {
        return Err(Failure::new(
            Code::InvalidRequest,
            "Use positive viewport dimensions.",
        ));
    }
    let mut report = |stage| {
        if progress(stage, 4) {
            Ok(())
        } else {
            Err(Failure::new(
                Code::Cancelled,
                "Viewport render cancelled before publication. No picture was written.",
            ))
        }
    };
    report(0)?;
    let project = scene.clone().prepare().map_err(Failure::file)?;
    report(1)?;
    let mut app = device(offscreen)??;
    report(2)?;
    let mut job = device(|| {
        install(app.world_mut(), project)?;
        // Select the viewport only in the disposable graphics world. The
        // caller's saved preference and history must survive unchanged.
        app.world_mut()
            .resource_mut::<crate::look::SceneLook>()
            .render
            .renderer = Renderer::Viewport;
        app.update();
        crate::PictureRender::start(app.world_mut(), request)
    })?
    .map_err(unavailable)?;
    report(3)?;
    let mut since = Instant::now();
    let pixels = loop {
        device(|| app.update())?;
        if let Some(result) = job.advance(1) {
            break result.map_err(unavailable)?;
        }
        // Poll cancellation during long light bakes without flooding stdout.
        if since.elapsed() >= Duration::from_millis(200) {
            report(3)?;
            since = Instant::now();
        }
    };
    report(4)?;
    Ok(pixels)
}
