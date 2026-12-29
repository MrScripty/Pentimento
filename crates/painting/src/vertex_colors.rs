//! Rasterize linear per-vertex colors in render order. A seam can have
//! two colors at a shared position, so welded indices would lose data.

use crate::SurfaceAtlas;
use glam::Vec4;

impl SurfaceAtlas {
    /// Interpolate straight linear RGBA at covered texel centres and gutters.
    /// The caller chooses how to encode the result and any underlying texture.
    pub fn vertex_colors(
        &self,
        colors: &[[f32; 4]],
        mut write: impl FnMut(u32, [f32; 4]),
    ) -> Result<(), String> {
        let surface = self.mesh();
        for face in 0..surface.face_count() as u32 {
            let corners = surface.render_corners(face);
            if corners.iter().any(|&v| v as usize >= colors.len()) {
                return Err("Missing color for a vertex on the surface".into());
            }
            let [a, b, c] = corners.map(|v| Vec4::from(colors[v as usize]));
            self.visit_face(face, |i, weights| {
                let value = a * weights.x + b * weights.y + c * weights.z;
                write(i, value.clamp(Vec4::ZERO, Vec4::ONE).to_array());
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{SurfaceAtlas, SurfaceMesh};

    #[test]
    fn split_corner_colors_interpolate_in_linear_space_on_each_island() {
        let vertices = [
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
        ];
        let uv = [[0., 0.], [0.4, 0.], [0., 1.], [0.6, 0.], [1., 0.], [1., 1.]];
        let surface = SurfaceMesh::new(&vertices, &uv, 0..6).unwrap();
        let atlas = SurfaceAtlas::new(surface.into(), 100, 100).unwrap();
        let mut colors = [[0., 0., 1., 1.]; 6];
        colors[0] = [1., 0., 0., 0.];
        colors[1] = [0., 1., 0., 1.];
        let mut samples = vec![[0.; 4]; 10_000];
        atlas
            .vertex_colors(&colors, |i, v| samples[i as usize] = v)
            .unwrap();
        let expected = [0.5325, 0.2625, 0.205, 0.4675];
        for (a, b) in samples[2010].into_iter().zip(expected) {
            assert!((a - b).abs() < 1e-5, "{:?}", samples[2010]);
        }
        assert_eq!(samples[2090], [0., 0., 1., 1.]);
        assert!(atlas.vertex_colors(&colors[..5], |_, _| {}).is_err());
    }
}
