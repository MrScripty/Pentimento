//! What the graphics card can hold.
//!
//! Bevy keeps all vertices of an object in one buffer and its indices in another. A
//! larger buffer than the graphics card supports would end the program, so an object is
//! checked before the scene gets it.

use bevy::prelude::*;
use bevy::render::renderer::RenderDevice;

/// Most bytes in one buffer. Programs without a window have no such limit.
pub(crate) fn largest_buffer(world: &World) -> u64 {
    let device = world.get_resource::<RenderDevice>();
    device.map_or(u64::MAX, |device| device.limits().max_buffer_size)
}

/// Why an object cannot be shown, if its buffers would be larger than `most` bytes.
pub(crate) fn check(mesh: &Mesh, most: u64) -> Result<(), String> {
    let vertices = mesh.count_vertices() as u64 * mesh.get_vertex_size();
    let indices = mesh.indices().map_or(0, |indices| indices.len() as u64 * 4);
    let largest = vertices.max(indices);
    if largest <= most {
        return Ok(());
    }
    let gigabytes = |bytes: u64| bytes as f64 / 1.0e9;
    Err(format!(
        "The graphics card takes at most {:.1} GB for one object, and this one needs {:.1} GB. Reduce it or divide it into several objects.",
        gigabytes(most),
        gigabytes(largest)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_beyond_the_largest_buffer_is_refused_with_both_sizes() {
        let mesh = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        let bytes = 24 * mesh.get_vertex_size();
        assert_eq!(check(&mesh, bytes), Ok(()));
        assert!(check(&mesh, bytes - 1).unwrap_err().contains("0.0 GB"));
        assert_eq!(largest_buffer(&World::new()), u64::MAX);
    }
}
