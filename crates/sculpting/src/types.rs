//! Core sculpting types.
//!
//! These types are designed for P2P sync compatibility, following the same
//! delta-compressed dab pattern as the painting system.

use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Type of sculpting deformation.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum DeformationType {
    /// Raise along the average normal of the area
    #[default]
    Push = 0,
    /// Pull vertices toward brush center
    Pull = 1,
    /// Drag the pressed area with the cursor
    Grab = 2,
    /// Smooth vertex positions with neighbors
    Smooth = 3,
    /// Flatten vertices to average plane
    Flatten = 4,
    /// Inflate vertices along their normals
    Inflate = 5,
    /// Pinch vertices toward brush center
    Pinch = 6,
    /// Crease along stroke path
    Crease = 7,
    /// Raise with a sharp profile that stays narrow however deep it gets
    DrawSharp = 8,
    /// Raise the area to a plane above it, hollows first
    Clay = 9,
    /// Clay with a square tip that turns with the stroke
    ClayStrips = 10,
    /// Raise to one height above the surface before the stroke
    Layer = 11,
    /// Raise and spread into a ball
    Blob = 12,
    /// Raise what is below the average plane
    Fill = 13,
    /// Lower what is above the average plane
    Scrape = 14,
    /// Drag the area like an elastic solid
    ElasticGrab = 15,
    /// Pull the surface along with the brush
    SnakeHook = 16,
    /// Drag the pressed area along the surface
    Thumb = 17,
    /// Push the surface along the stroke
    Nudge = 18,
    /// Turn the pressed area around its normal
    Twist = 19,
    /// Paint protection
    Mask = 20,
}

impl DeformationType {
    /// Every tool.
    pub const ALL: [Self; 21] = [
        Self::Push,
        Self::Pull,
        Self::Grab,
        Self::Smooth,
        Self::Flatten,
        Self::Inflate,
        Self::Pinch,
        Self::Crease,
        Self::DrawSharp,
        Self::Clay,
        Self::ClayStrips,
        Self::Layer,
        Self::Blob,
        Self::Fill,
        Self::Scrape,
        Self::ElasticGrab,
        Self::SnakeHook,
        Self::Thumb,
        Self::Nudge,
        Self::Twist,
        Self::Mask,
    ];

    /// Whether the tool moves the area picked up at the press for the complete
    /// stroke, instead of stamping dabs along the way.
    pub fn is_anchored(self) -> bool {
        matches!(
            self,
            Self::Grab | Self::ElasticGrab | Self::Thumb | Self::Twist
        )
    }

    /// Whether the cursor leaves the surface and moves freely in space, at the
    /// depth of the press.
    pub fn moves_freely(self) -> bool {
        self.is_anchored() || self == Self::SnakeHook
    }
}

/// Header for a sculpt stroke packet.
///
/// Contains metadata for a stroke and base position for delta compression.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SculptStrokeHeader {
    /// Schema version
    pub version: u8,
    /// Mesh ID being sculpted
    pub mesh_id: u32,
    /// Unique stroke identifier
    pub stroke_id: u64,
    /// Timestamp in milliseconds (for ordering)
    pub timestamp_ms: u64,
    /// Deformation type for this stroke
    pub deformation_type: DeformationType,
    /// Base brush radius (world units × 1000)
    pub base_radius: u32,
    /// Brush strength 0-255
    pub strength: u8,
    /// Bit 0: the tool was reversed. Bit 1: the mask was smoothed instead of
    /// painted. Bits 2 to 4: the stroke was mirrored across the X, Y and Z axis.
    /// Other bits are reserved.
    pub flags: u8,
    /// Base position for delta compression (fixed-point ×1000)
    pub base_x: i32,
    pub base_y: i32,
    pub base_z: i32,
}

/// A single sculpt dab.
///
/// Uses delta compression for position (relative to previous dab or base).
/// When deltas exceed i8 range, a new packet is created with updated base.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct SculptDab {
    /// Delta x from previous dab (×100 scale, +/-127 max)
    pub dx: i8,
    /// Delta y from previous dab (×100 scale, +/-127 max)
    pub dy: i8,
    /// Delta z from previous dab (×100 scale, +/-127 max)
    pub dz: i8,
    /// Pressure 0-255
    pub pressure: u8,
    /// Radius scale 0-255 (maps to 0.5x-2.0x)
    pub radius_scale: u8,
    /// Quantized normal direction hint
    pub normal_hint: u8,
    /// Padding for 8-byte alignment
    pub _padding: [u8; 2],
}

impl SculptDab {
    /// Decode radius scale to multiplier (0.5 to 2.0).
    pub fn radius_multiplier(&self) -> f32 {
        0.5 + (self.radius_scale as f32 / 255.0) * 1.5
    }

    /// Encode radius multiplier (0.5 to 2.0) to scale byte.
    pub fn encode_radius_scale(multiplier: f32) -> u8 {
        let clamped = multiplier.clamp(0.5, 2.0);
        ((clamped - 0.5) / 1.5 * 255.0) as u8
    }

    /// Decode normal hint to a unit vector on the 16-by-16 spherical grid.
    ///
    /// This inverts the encoder's azimuth offset. Existing v1 bytes are unchanged,
    /// but their decoded direction differs from the former offset-free decoder.
    pub fn decode_normal(&self) -> Vec3 {
        // Simple sphere mapping: hint encodes phi (0-15) and theta (0-15)
        let phi_idx = (self.normal_hint >> 4) as f32;
        let theta_idx = (self.normal_hint & 0x0F) as f32;

        let phi = phi_idx / 16.0 * std::f32::consts::PI;
        // Undo the +PI offset in encode_normal; keep the existing bin edges.
        let theta = theta_idx / 16.0 * std::f32::consts::TAU - std::f32::consts::PI;

        Vec3::new(phi.sin() * theta.cos(), phi.sin() * theta.sin(), phi.cos())
    }

    /// Encode unit normal to hint byte.
    pub fn encode_normal(normal: Vec3) -> u8 {
        let n = normal.normalize_or_zero();
        let phi = n.z.clamp(-1.0, 1.0).acos();
        let theta = n.y.atan2(n.x);

        let phi_idx = ((phi / std::f32::consts::PI) * 16.0) as u8;
        let theta_idx = (((theta + std::f32::consts::PI) / std::f32::consts::TAU) * 16.0) as u8;

        (phi_idx.min(15) << 4) | theta_idx.min(15)
    }
}

/// A complete sculpt stroke packet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SculptStrokePacket {
    pub header: SculptStrokeHeader,
    pub dabs: Vec<SculptDab>,
}

/// Which tessellation algorithm to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TessellationMode {
    /// Edge length in screen pixels at the brush. Splits edges that would appear
    /// too long. Detail that is finer already stays, except for slivers.
    #[default]
    ScreenSpace,
    /// Edge length in mesh units, whatever the distance of the camera.
    Constant,
    /// Budget + curvature: global vertex budget from render camera pixel coverage,
    /// with curvature-prioritized split/collapse within that budget.
    BudgetCurvature,
}

/// Configuration for tessellation behavior.
///
/// Values are configurable and should not be treated as magic numbers.
#[derive(Debug, Clone)]
pub struct TessellationConfig {
    /// Which tessellation algorithm to use (default: ScreenSpace)
    pub mode: TessellationMode,

    // --- ScreenSpace mode fields ---
    /// Target edge length in screen pixels (default: 6.0)
    pub target_pixels: f32,
    /// Target edge length in mesh units in Constant mode (default: 0.02)
    pub target_length: f32,
    /// Split edges larger than target × split_ratio (default: 1.5)
    pub split_ratio: f32,
    /// Collapse slivers with an edge smaller than target × collapse_ratio (default: 0.4)
    pub collapse_ratio: f32,

    // --- BudgetCurvature mode fields ---
    /// Dihedral angle above which an edge is a split candidate (radians, default: 0.1 ~6°).
    /// Higher curvature edges are split first within the vertex budget.
    pub curvature_split_threshold: f32,
    /// Dihedral angle below which an edge is a collapse candidate (radians, default: 0.03 ~2°).
    /// Lower curvature edges are collapsed first.
    pub curvature_collapse_threshold: f32,
    /// Minimum world-space edge length — never split edges shorter than this (default: 0.001).
    /// Prevents degenerate triangles from repeated splits at high-curvature points.
    pub min_edge_length: f32,
    /// Vertex-per-pixel multiplier for budget calculation (default: 1.0).
    /// The budget is `pixel_coverage * vertices_per_pixel`.
    pub vertices_per_pixel: f32,

    // --- Shared fields ---
    /// Minimum face count to preserve - never collapse below this (default: 4)
    pub min_faces: usize,
    /// Maximum faces per chunk - hard safety limit on total mesh size (default: 50000)
    pub max_faces_per_chunk: usize,
    /// Maximum split passes per dab (default: 16).
    /// Every pass halves the edges created by the previous one, and refining stops
    /// as soon as no edge is too long.
    pub max_tessellation_iterations: usize,
    /// Maximum edge splits per pass (default: 2048).
    /// Bounds the time of a single dab; the next dab continues refining.
    pub max_splits_per_pass: usize,
    /// Whether edge collapse is enabled.
    ///
    /// Now enabled by default after implementing comprehensive safety checks:
    /// - Ring boundary detection prevents boundary vertex collapse
    /// - Edge flip fallback when 3+ shared neighbors detected
    /// - Face flip prevention checks normal direction changes
    pub collapse_enabled: bool,
}

impl Default for TessellationConfig {
    fn default() -> Self {
        Self {
            mode: TessellationMode::default(),
            // ScreenSpace
            target_pixels: 6.0,
            target_length: 0.02,
            split_ratio: 1.5,
            collapse_ratio: 0.4,
            // BudgetCurvature
            curvature_split_threshold: 0.1,     // ~6 degrees
            curvature_collapse_threshold: 0.03, // ~2 degrees
            min_edge_length: 0.001,
            vertices_per_pixel: 1.0,
            // Shared
            min_faces: 4,
            max_faces_per_chunk: 50000,
            max_tessellation_iterations: 16,
            max_splits_per_pass: 2048,
            collapse_enabled: true,
        }
    }
}

/// Configuration for mesh chunk sizing.
///
/// A chunk is the unit of copying, scanning and uploading during a stroke. Smaller
/// chunks follow the brush more closely but add seam vertices.
///
/// Values are configurable and should not be treated as magic numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkConfig {
    /// Below this face count, consider merging with neighbor (default: 500)
    pub min_faces: usize,
    /// Above this face count, consider splitting (default: 3000)
    pub max_faces: usize,
    /// Ideal working size (default: 1500)
    pub target_faces: usize,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self {
            min_faces: 500,
            max_faces: 3000,
            target_faces: 1500,
        }
    }
}

impl ChunkConfig {
    /// Sizes for a surface of this many faces. Large meshes use larger chunks, so
    /// the number of chunks, and with it the cost of drawing them, stays moderate.
    pub fn for_faces(faces: usize) -> Self {
        let max_faces = (faces / 512).clamp(3000, 20_000);
        Self {
            min_faces: max_faces / 6,
            max_faces,
            target_faces: max_faces / 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{PI, TAU};

    // Floor quantization contributes at most one polar bin plus one azimuth
    // bin along a spherical path. This conservative bound includes the clamped
    // south pole and +PI seam; it is not a nearest-neighbor error claim.
    const MAX_NORMAL_ERROR: f32 = PI / 16.0 + TAU / 16.0 + 1e-5;

    fn dab_with_normal_hint(normal_hint: u8) -> SculptDab {
        SculptDab {
            dx: 0,
            dy: 0,
            dz: 0,
            pressure: 255,
            radius_scale: 85,
            normal_hint,
            _padding: [0, 0],
        }
    }

    fn angular_error(normal: Vec3, decoded: Vec3) -> f32 {
        normal.normalize().dot(decoded).clamp(-1.0, 1.0).acos()
    }

    #[test]
    fn normal_hint_encoder_preserves_golden_bytes_and_dab_layout() {
        // Literal v1 bytes protect the existing encoder independently of decode.
        let cases = [
            (Vec3::new(1.0, 0.0, 0.0), 0x88),
            (Vec3::new(0.0, 1.0, 0.0), 0x8c),
            (Vec3::new(-1.0, 0.0, 0.0), 0x8f),
            (Vec3::new(0.0, -1.0, 0.0), 0x84),
            (Vec3::new(0.0, 0.0, 1.0), 0x08),
            (Vec3::new(0.0, 0.0, -1.0), 0xf8),
            (Vec3::new(1.0, 2.0, 3.0), 0x3a),
            (Vec3::new(-2.0, 1.0, -3.0), 0xce),
            (Vec3::new(-1.0, -2.0, 3.0), 0x32),
            (Vec3::new(2.0, -1.0, -3.0), 0xc6),
        ];
        assert_eq!(std::mem::size_of::<SculptDab>(), 8);
        for (normal, expected) in cases {
            let encoded = SculptDab::encode_normal(normal);
            assert_eq!(encoded, expected, "normal {normal:?}");
            let dab = SculptDab {
                dx: -1,
                dy: 2,
                dz: -3,
                pressure: 127,
                radius_scale: SculptDab::encode_radius_scale(1.0),
                normal_hint: encoded,
                _padding: [0, 0],
            };
            assert_eq!(
                bytemuck::bytes_of(&dab),
                &[255, 2, 253, 127, 85, expected, 0, 0]
            );
            assert_eq!(dab.radius_multiplier(), 1.0);
        }
    }

    #[test]
    fn normal_hint_roundtrips_cardinal_and_mixed_directions() {
        for normal in [
            Vec3::X,
            Vec3::Y,
            Vec3::NEG_X,
            Vec3::NEG_Y,
            Vec3::Z,
            Vec3::NEG_Z,
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::new(-2.0, 1.0, -3.0),
            Vec3::new(-1.0, -2.0, 3.0),
            Vec3::new(2.0, -1.0, -3.0),
        ] {
            let hint = SculptDab::encode_normal(normal);
            let decoded = dab_with_normal_hint(hint).decode_normal();
            let error = angular_error(normal, decoded);
            assert!(
                error <= MAX_NORMAL_ERROR,
                "normal {normal:?}, hint {hint:#04x}, error {error}"
            );
        }
        // The equatorial zero-azimuth bin must point along +X, not -X.
        assert!(dab_with_normal_hint(0x88).decode_normal().distance(Vec3::X) < 1e-6);
    }

    #[test]
    fn normal_hint_seam_keeps_both_sides_near_negative_x() {
        // Signed zero selects the two atan2 endpoints. +PI remains clamped to
        // bin 15 while -PI selects bin 0; preserving those bytes is intentional.
        for (normal, expected_hint) in [
            (Vec3::new(-1.0, 0.0, 0.0), 0x8f),
            (Vec3::new(-1.0, -0.0, 0.0), 0x80),
            (Vec3::new(-1.0, 1e-4, 0.0), 0x8f),
            (Vec3::new(-1.0, -1e-4, 0.0), 0x80),
        ] {
            let hint = SculptDab::encode_normal(normal);
            assert_eq!(hint, expected_hint);
            let decoded = dab_with_normal_hint(hint).decode_normal();
            assert!(angular_error(normal, decoded) <= TAU / 16.0 + 1e-5);
        }
    }

    #[test]
    fn normal_hint_poles_preserve_existing_polar_quantization() {
        let north = dab_with_normal_hint(SculptDab::encode_normal(Vec3::Z)).decode_normal();
        let south = dab_with_normal_hint(SculptDab::encode_normal(Vec3::NEG_Z)).decode_normal();
        assert!(north.distance(Vec3::Z) < 1e-6);
        // The stored polar index is capped at 15, so south is one bin short of PI.
        assert!((angular_error(Vec3::NEG_Z, south) - PI / 16.0).abs() < 1e-5);
        assert!(south.x > 0.0);
    }

    #[test]
    fn normal_hint_all_bytes_decode_to_finite_unit_vectors() {
        for hint in u8::MIN..=u8::MAX {
            let decoded = dab_with_normal_hint(hint).decode_normal();
            assert!(decoded.is_finite(), "hint {hint:#04x}");
            assert!((decoded.length() - 1.0).abs() < 1e-6, "hint {hint:#04x}");
        }
    }

    #[test]
    fn normal_hint_roundtrip_stays_within_conservative_angular_bound() {
        // Deterministic samples across all octants and bin boundaries, including
        // both seam endpoints and poles. This does not qualify invalid normals.
        for latitude in 0..=128 {
            let phi = latitude as f32 / 128.0 * PI;
            for longitude in 0..=256 {
                let theta = longitude as f32 / 256.0 * TAU - PI;
                let normal = Vec3::new(phi.sin() * theta.cos(), phi.sin() * theta.sin(), phi.cos());
                let hint = SculptDab::encode_normal(normal);
                let decoded = dab_with_normal_hint(hint).decode_normal();
                let error = angular_error(normal, decoded);
                assert!(
                    error <= MAX_NORMAL_ERROR,
                    "normal {normal:?}, hint {hint:#04x}, error {error}"
                );
            }
        }
    }
}
