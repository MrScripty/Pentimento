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

/// Headless callers keep the original dimensions even if a different
/// device may later need a smaller texture to display the project.
pub(crate) fn texture_edge(world: &World) -> u32 {
    world
        .get_resource::<RenderDevice>()
        .map_or(painting::MAX_CANVAS_SIZE, |d| {
            d.limits().max_texture_dimension_2d
        })
}

pub(crate) fn texture((w, h): (u32, u32), edge: u32) -> Result<(), String> {
    if !painting::valid_extent(w, h) {
        return Err(format!(
            "Texture {w} × {h} exceeds texel indexing or address space."
        ));
    }
    if w.max(h) > edge {
        return Err(format!(
            "Texture {w} × {h} needs a larger graphics device. This device supports up to {edge} texels per side. Resize a copy or open it headlessly."
        ));
    }
    Ok(())
}

/// Why an object cannot be shown, if its buffers would be larger than `most` bytes.
pub(crate) fn check(mesh: &Mesh, most: u64) -> Result<(), String> {
    let vertices = mesh.count_vertices() as u64 * mesh.get_vertex_size();
    let indices = mesh
        .get_index_buffer_bytes()
        .map_or(0, |bytes| bytes.len() as u64);
    let largest = vertices.max(indices);
    if largest <= most {
        return Ok(());
    }
    Err(format!(
        "The graphics card accepts up to {} per buffer. This object needs {}. Reduce it or divide it into several objects.",
        painting::memory::amount(most),
        painting::memory::amount(largest)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textures_use_the_device_limit_only_for_display() {
        let size = (8192, 3);
        assert!(texture(size, texture_edge(&World::new())).is_ok());
        let problem = texture(size, 4096).unwrap_err();
        assert!(problem.contains("8192") && problem.contains("4096"));
        assert!(texture((0, 3), 4096).is_err());
    }

    #[test]
    fn an_object_beyond_the_largest_buffer_is_refused_with_both_sizes() {
        let mesh = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        let bytes = 24 * mesh.get_vertex_size();
        assert_eq!(check(&mesh, bytes), Ok(()));
        let error = check(&mesh, bytes - 1).unwrap_err();
        assert!(error.contains(&format!("{bytes} bytes")));
        assert!(error.contains(&format!("{} bytes", bytes - 1)));
        assert_eq!(largest_buffer(&World::new()), u64::MAX);
    }

    #[test]
    fn the_index_buffer_uses_the_mesh_index_width() {
        use bevy::mesh::Indices;
        let mut mesh = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
        mesh.insert_indices(Indices::U16([0, 1, 2].repeat(1024)));
        assert!(check(&mesh, 6144).is_ok());
        mesh.insert_indices(Indices::U32([0, 1, 2].repeat(1024)));
        assert!(check(&mesh, 6144).is_err());
        assert!(check(&mesh, 12288).is_ok());
    }
}
