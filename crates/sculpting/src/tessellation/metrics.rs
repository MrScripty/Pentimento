//! Screen-space scale for choosing detail.

use glam::{Mat4, Vec3, Vec4, Vec4Swizzles};

/// Screen-space configuration for choosing detail.
///
/// Vertex positions are in **local/object space**, so the
/// `model_matrix` (local-to-world transform) must be provided to correctly
/// compute screen-space edge lengths via the model-view-projection matrix.
#[derive(Debug, Clone)]
pub struct ScreenSpaceConfig {
    /// View-projection matrix (clip-from-world: projection × view)
    pub view_projection: Mat4,
    /// Model matrix (local-to-world: the mesh entity's GlobalTransform)
    pub model_matrix: Mat4,
    /// Viewport width in pixels
    pub viewport_width: f32,
    /// Viewport height in pixels
    pub viewport_height: f32,
    /// Precomputed model-view-projection matrix (clip-from-local)
    mvp: Mat4,
}

impl Default for ScreenSpaceConfig {
    fn default() -> Self {
        Self {
            view_projection: Mat4::IDENTITY,
            model_matrix: Mat4::IDENTITY,
            viewport_width: 1920.0,
            viewport_height: 1080.0,
            mvp: Mat4::IDENTITY,
        }
    }
}

impl ScreenSpaceConfig {
    /// Create a new screen-space config with the given viewport dimensions.
    pub fn new(view_projection: Mat4, width: f32, height: f32) -> Self {
        Self {
            view_projection,
            model_matrix: Mat4::IDENTITY,
            viewport_width: width,
            viewport_height: height,
            mvp: view_projection,
        }
    }

    /// Create a screen-space config with a model matrix for local-to-world transform.
    ///
    /// This is the correct constructor when vertex positions are in local/object space
    /// . The model matrix transforms them to world space
    /// before the view-projection maps to clip space.
    pub fn with_model_matrix(
        view_projection: Mat4,
        model_matrix: Mat4,
        width: f32,
        height: f32,
    ) -> Self {
        let mvp = view_projection * model_matrix;
        Self {
            view_projection,
            model_matrix,
            viewport_width: width,
            viewport_height: height,
            mvp,
        }
    }

    /// Project a local-space point to normalized device coordinates.
    ///
    /// Uses the precomputed model-view-projection matrix to correctly transform
    /// from local/object space through world space to clip space.
    pub fn project_to_ndc(&self, local_pos: Vec3) -> Option<Vec3> {
        let clip = self.mvp * Vec4::new(local_pos.x, local_pos.y, local_pos.z, 1.0);

        // Check if behind camera
        if clip.w <= 0.0 {
            return None;
        }

        // Perspective divide
        let ndc = Vec3::new(clip.x / clip.w, clip.y / clip.w, clip.z / clip.w);
        Some(ndc)
    }

    /// Project a local-space point to screen coordinates.
    pub fn project_to_screen(&self, local_pos: Vec3) -> Option<(f32, f32)> {
        let ndc = self.project_to_ndc(local_pos)?;

        // Convert NDC (-1 to 1) to screen coordinates
        let screen_x = (ndc.x + 1.0) * 0.5 * self.viewport_width;
        let screen_y = (1.0 - ndc.y) * 0.5 * self.viewport_height; // Y is flipped

        Some((screen_x, screen_y))
    }

    /// Pixels covered by one local unit at a point, in the most magnified
    /// direction. This is the scale of the surface as if it faced the camera, so
    /// detail does not thin out toward the silhouette. `None` behind the camera.
    pub fn pixels_per_unit(&self, local_pos: Vec3) -> Option<f32> {
        let clip = self.mvp * local_pos.extend(1.0);
        if clip.w <= 0.0 {
            return None;
        }
        // Derivative of the perspective divide with respect to the position.
        let row = |i, size: f32| {
            let (row, value) = (self.mvp.row(i).xyz(), clip[i]);
            (row * clip.w - self.mvp.row(3).xyz() * value) / (clip.w * clip.w) * (size * 0.5)
        };
        let (x, y) = (row(0, self.viewport_width), row(1, self.viewport_height));
        // Largest singular value of the 2x3 matrix with these rows.
        let (xx, yy, xy) = (x.length_squared(), y.length_squared(), x.dot(y));
        let scale = ((xx + yy + ((xx - yy).powi(2) + 4.0 * xy * xy).sqrt()) * 0.5).sqrt();
        (scale.is_finite() && scale > 0.0).then_some(scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_screen_space_config_default() {
        let config = ScreenSpaceConfig::default();
        assert_eq!(config.viewport_width, 1920.0);
        assert_eq!(config.viewport_height, 1080.0);
    }

    #[test]
    fn test_project_to_screen_identity() {
        let config = ScreenSpaceConfig::default();

        // With identity matrix, (0, 0, 0) should project to center of screen
        // (NDC 0,0 -> screen center)
        if let Some((x, y)) = config.project_to_screen(Vec3::ZERO) {
            assert!((x - 960.0).abs() < 1.0);
            assert!((y - 540.0).abs() < 1.0);
        }
    }

    #[test]
    fn pixel_scale_follows_distance_and_model_scale_not_orientation() {
        let projection = glam::camera::rh::proj::directx::perspective(1.0, 1.5, 0.1, 100.0);
        let scale_at = |distance: f32, model: Mat4| {
            let view =
                glam::camera::rh::view::look_at_mat4(Vec3::X * distance, Vec3::ZERO, Vec3::Y);
            ScreenSpaceConfig::with_model_matrix(projection * view, model, 1500.0, 1000.0)
                .pixels_per_unit(Vec3::ZERO)
        };
        // Pinhole: focal length in pixels over distance.
        let expected = 500.0 / 0.5f32.tan() / 4.0;
        let near = scale_at(4.0, Mat4::IDENTITY).unwrap();
        assert!((near - expected).abs() < 0.1, "{near} vs {expected}");
        let far = scale_at(8.0, Mat4::from_rotation_z(1.0)).unwrap();
        assert!((far * 2.0 - expected).abs() < 0.1);
        let doubled = scale_at(4.0, Mat4::from_scale(Vec3::splat(2.0))).unwrap();
        assert!((doubled - 2.0 * expected).abs() < 0.2);
        let behind = Mat4::from_translation(Vec3::X * 10.0);
        assert_eq!(scale_at(4.0, behind), None);
    }
}
