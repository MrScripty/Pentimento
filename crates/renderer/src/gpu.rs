//! Native compute. Everything that the card does for a picture is in [path].
use super::{Studio, Vec3};
use bytemuck::{Pod, Zeroable};
use pollster::block_on;
use std::time::Duration;
use wgpu::*;

pub(crate) mod path;

fn adapter() -> Result<Adapter, String> {
    let options = InstanceDescriptor::new_without_display_handle_from_env();
    let backends = options.backends & Backends::PRIMARY;
    if (backends & Instance::enabled_backend_features()).is_empty() {
        return Err("No native GPU compute backend is enabled".into());
    }
    let instance = Instance::new(InstanceDescriptor {
        backends,
        ..options
    });
    let requested = match std::env::var("WGPU_ADAPTER_NAME") {
        Ok(name) => name.to_lowercase(),
        Err(std::env::VarError::NotPresent) => String::new(),
        Err(std::env::VarError::NotUnicode(_)) => return Err("Invalid GPU adapter name".into()),
    };
    block_on(instance.enumerate_adapters(backends))
        .into_iter()
        .filter(|a| {
            let info = a.get_info();
            matches!(
                info.device_type,
                DeviceType::DiscreteGpu | DeviceType::IntegratedGpu
            ) && info.name.to_lowercase().contains(&requested)
        })
        .min_by_key(|a| a.get_info().device_type != DeviceType::DiscreteGpu)
        .ok_or_else(|| {
            "No matching hardware GPU. Check WGPU_ADAPTER_NAME or select CPU rendering.".into()
        })
}

fn checked<T>(device: &Device, operation: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let scopes = [
        ErrorFilter::Internal,
        ErrorFilter::OutOfMemory,
        ErrorFilter::Validation,
    ]
    .map(|filter| device.push_error_scope(filter));
    let mut result = operation();
    for scope in scopes.into_iter().rev() {
        if let Some(error) = block_on(scope.pop()) {
            let mut text = format!("GPU computation failed: {error}");
            // Its own text leaves out where a shader is wrong.
            let mut inner = std::error::Error::source(&error);
            while let Some(reason) = inner {
                text += &format!("\n  {reason}");
                inner = reason.source();
            }
            result = Err(text);
        }
    }
    result
}

fn binding(binding: u32, buf: &Buffer) -> BindGroupEntry<'_> {
    BindGroupEntry {
        binding,
        resource: buf.as_entire_binding(),
    }
}
