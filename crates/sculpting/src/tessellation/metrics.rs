//! Screen-space scale and mesh quality metrics for tessellation.

use glam::{Mat4, Vec3, Vec4, Vec4Swizzles};
use painting::half_edge::{FaceId, HalfEdgeMesh, VertexId};

/// Screen-space configuration for choosing detail.
///
/// Vertex positions in the HalfEdgeMesh are in **local/object space**, so the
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
    /// (which they are in HalfEdgeMesh). The model matrix transforms them to world space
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

// =============================================================================
// Mesh Quality Metrics
// =============================================================================

/// Mesh quality metrics for monitoring tessellation health.
///
/// These metrics help detect potential mesh corruption or quality issues
/// during dynamic tessellation operations.
#[derive(Debug, Clone, Default)]
pub struct MeshQuality {
    /// Minimum aspect ratio of any triangle (0-1, 1 = equilateral)
    pub min_aspect_ratio: f32,
    /// Maximum aspect ratio of any triangle
    pub max_aspect_ratio: f32,
    /// Average aspect ratio across all triangles
    pub avg_aspect_ratio: f32,
    /// Minimum vertex valence (number of edges per vertex)
    pub min_valence: usize,
    /// Maximum vertex valence
    pub max_valence: usize,
    /// Average vertex valence
    pub avg_valence: f32,
    /// Number of degenerate triangles (near-zero area)
    pub degenerate_faces: usize,
    /// Number of non-manifold vertices (ring mismatch)
    pub non_manifold_vertices: usize,
    /// Number of non-manifold edges (more than 2 adjacent faces)
    pub non_manifold_edges: usize,
}

impl MeshQuality {
    /// Check if mesh quality is acceptable for sculpting.
    ///
    /// Returns true if:
    /// - No degenerate faces
    /// - No non-manifold geometry
    /// - All valences >= 3
    /// - Minimum aspect ratio > 0.01
    pub fn is_acceptable(&self) -> bool {
        self.degenerate_faces == 0
            && self.non_manifold_vertices == 0
            && self.non_manifold_edges == 0
            && self.min_valence >= 3
            && self.min_aspect_ratio > 0.01
    }

    /// Get a human-readable summary of any quality issues.
    pub fn issues_summary(&self) -> Option<String> {
        let mut issues = Vec::new();

        if self.degenerate_faces > 0 {
            issues.push(format!("{} degenerate faces", self.degenerate_faces));
        }
        if self.non_manifold_vertices > 0 {
            issues.push(format!(
                "{} non-manifold vertices",
                self.non_manifold_vertices
            ));
        }
        if self.non_manifold_edges > 0 {
            issues.push(format!("{} non-manifold edges", self.non_manifold_edges));
        }
        if self.min_valence < 3 {
            issues.push(format!("min valence {} < 3", self.min_valence));
        }
        if self.min_aspect_ratio <= 0.01 {
            issues.push(format!(
                "min aspect ratio {:.4} (near-degenerate)",
                self.min_aspect_ratio
            ));
        }

        if issues.is_empty() {
            None
        } else {
            Some(issues.join(", "))
        }
    }
}

/// Calculate mesh quality metrics.
///
/// This function analyzes the mesh to compute quality metrics useful for
/// monitoring tessellation health and detecting potential issues.
pub fn calculate_mesh_quality(mesh: &HalfEdgeMesh) -> MeshQuality {
    let mut quality = MeshQuality {
        min_aspect_ratio: f32::MAX,
        max_aspect_ratio: 0.0,
        avg_aspect_ratio: 0.0,
        min_valence: usize::MAX,
        max_valence: 0,
        avg_valence: 0.0,
        degenerate_faces: 0,
        non_manifold_vertices: 0,
        non_manifold_edges: 0,
    };

    let mut total_aspect_ratio = 0.0;
    let mut face_count = 0;

    // Calculate face-based metrics
    for i in 0..mesh.face_count() {
        let face_id = FaceId(i as u32);
        let verts = mesh.get_face_vertices(face_id);

        if verts.len() < 3 {
            quality.degenerate_faces += 1;
            continue;
        }

        // Get vertex positions
        let positions: Vec<Vec3> = verts
            .iter()
            .filter_map(|&vid| mesh.vertex(vid).map(|v| v.position))
            .collect();

        if positions.len() < 3 {
            quality.degenerate_faces += 1;
            continue;
        }

        // Calculate aspect ratio (ratio of shortest to longest edge)
        let e0 = positions[1] - positions[0];
        let e1 = positions[2] - positions[1];
        let e2 = positions[0] - positions[2];

        let l0 = e0.length();
        let l1 = e1.length();
        let l2 = e2.length();

        let min_edge = l0.min(l1).min(l2);
        let max_edge = l0.max(l1).max(l2);

        // Check for degenerate (zero-area) triangles
        let area = e0.cross(-e2).length() * 0.5;
        if area < 1e-10 {
            quality.degenerate_faces += 1;
            continue;
        }

        let aspect_ratio = if max_edge > 0.0 {
            min_edge / max_edge
        } else {
            0.0
        };

        quality.min_aspect_ratio = quality.min_aspect_ratio.min(aspect_ratio);
        quality.max_aspect_ratio = quality.max_aspect_ratio.max(aspect_ratio);
        total_aspect_ratio += aspect_ratio;
        face_count += 1;
    }

    if face_count > 0 {
        quality.avg_aspect_ratio = total_aspect_ratio / face_count as f32;
    }

    // Calculate vertex-based metrics
    let mut total_valence = 0;
    let mut vertex_count = 0;

    for vertex in mesh.vertices() {
        // Skip orphaned vertices
        if vertex.outgoing_half_edge.is_none() {
            continue;
        }

        let neighbors = mesh.get_adjacent_vertices(vertex.id);
        let faces = mesh.get_vertex_faces(vertex.id);
        let valence = neighbors.len();

        // Check for non-manifold vertices (ring mismatch)
        // For interior vertices: neighbors.len() == faces.len()
        // For boundary vertices: neighbors.len() == faces.len() + 1
        let is_boundary = mesh.is_boundary_vertex(vertex.id);
        let expected_diff = if is_boundary { 1 } else { 0 };
        if neighbors.len().saturating_sub(faces.len()) != expected_diff
            && !neighbors.is_empty()
            && !faces.is_empty()
        {
            quality.non_manifold_vertices += 1;
        }

        if valence > 0 {
            quality.min_valence = quality.min_valence.min(valence);
            quality.max_valence = quality.max_valence.max(valence);
            total_valence += valence;
            vertex_count += 1;
        }
    }

    if vertex_count > 0 {
        quality.avg_valence = total_valence as f32 / vertex_count as f32;
    }
    if quality.min_valence == usize::MAX {
        quality.min_valence = 0;
    }
    if quality.min_aspect_ratio == f32::MAX {
        quality.min_aspect_ratio = 0.0;
    }

    // Check for non-manifold edges (edges with more than 2 adjacent faces)
    // This is expensive, so we only check a sample
    for he in mesh.half_edges() {
        if he.face.is_none() {
            continue;
        }
        // An edge is non-manifold if it has a twin with a twin pointing somewhere else
        // (more than 2 faces share the edge)
        if let Some(twin_id) = he.twin {
            if let Some(twin) = mesh.half_edge(twin_id) {
                if twin.twin != Some(he.id) {
                    quality.non_manifold_edges += 1;
                }
            }
        }
    }

    quality
}

/// Validate that a vertex has acceptable valence for sculpting.
///
/// Vertices with valence < 3 or > 20 may cause issues during tessellation.
pub fn is_valid_valence(mesh: &HalfEdgeMesh, vertex_id: VertexId) -> bool {
    let neighbors = mesh.get_adjacent_vertices(vertex_id);
    let valence = neighbors.len();
    valence >= 3 && valence <= 20
}

/// Calculate the aspect ratio of a triangle (0-1, 1 = equilateral).
///
/// Returns the ratio of the shortest edge to the longest edge.
pub fn calculate_triangle_aspect_ratio(p0: Vec3, p1: Vec3, p2: Vec3) -> f32 {
    let e0 = (p1 - p0).length();
    let e1 = (p2 - p1).length();
    let e2 = (p0 - p2).length();

    let min_edge = e0.min(e1).min(e2);
    let max_edge = e0.max(e1).max(e2);

    if max_edge > 0.0 {
        min_edge / max_edge
    } else {
        0.0
    }
}

/// Check if a triangle is degenerate (near-zero area).
pub fn is_degenerate_triangle(p0: Vec3, p1: Vec3, p2: Vec3, tolerance: f32) -> bool {
    let e0 = p1 - p0;
    let e1 = p2 - p0;
    let area = e0.cross(e1).length() * 0.5;
    area < tolerance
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
