//! Transfer between editable project objects and the headless sculpting tools.
use super::*;
pub use sculpting::author::{
    Action as SculptAction, Guide as SculptGuide, Sample as SculptSample, Stroke as SculptStroke,
};
pub use sculpting::{
    Alpha as SculptAlpha, BrushPreset as SculptBrush, DeformationType as SculptTool,
    FalloffCurve as SculptFalloff, Filter as SculptFilter, FlowSettings, LevelChange,
    MaskOperation,
};
use sculpting::{Cancel, ChunkedMesh};

/// A quadrangle consists of two triangles. Level zero is the coarsest level.
#[derive(schemars::JsonSchema, Debug, Clone, PartialEq, Serialize)]
pub struct SculptInfo {
    pub level: usize,
    pub levels: usize,
    pub triangles: usize,
    pub quadrangles: usize,
    pub masked: bool,
}

impl From<&ChunkedMesh> for SculptInfo {
    fn from(mesh: &ChunkedMesh) -> Self {
        Self {
            level: mesh.level(),
            levels: mesh.level_count(),
            triangles: mesh.total_face_count(),
            quadrangles: mesh.quad_count(),
            masked: mesh.is_masked(),
        }
    }
}

/// A sculpt face refers to welded vertices, even across UV seams.
#[derive(schemars::JsonSchema, Debug, Clone, Copy, Serialize)]
#[serde(untagged)]
pub enum SculptFace {
    Triangle([u32; 3]),
    Quadrangle([u32; 4]),
}

/// One position, normal and protection value per welded vertex. Faces
/// contain three or four zero-based indices. UVs index triangle corners.
#[derive(schemars::JsonSchema, Debug, Serialize)]
pub struct SculptData {
    pub info: SculptInfo,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub mask: Vec<f32>,
    pub triangles: Vec<[u32; 3]>,
    pub uvs: Vec<[[f32; 2]; 3]>,
    pub faces: Vec<SculptFace>,
}

impl ObjectDocument {
    fn take_sculpt(&mut self) -> Result<ChunkedMesh, String> {
        if self.canvas.is_some() || self.polygons.is_some() {
            return Err("Sculpt a triangle mesh or existing sculpt surface".into());
        }
        if self.animation.is_some() {
            return Err(crate::animation::DETACH.into());
        }
        if let Some(surface) = self.surface.take() {
            return Ok(surface.0);
        }
        let mesh = self.mesh.take().ok_or("Missing mesh")?;
        if mesh.has_colors() || mesh.has_uv1() {
            return Err(super::PROTECTED.into());
        }
        ChunkedMesh::from_bevy_mesh(&Arc::unwrap_or_clone(mesh).restore())
            .map_err(|e| format!("Cannot sculpt this object. {e}"))
    }

    fn rebuild(
        &mut self,
        textures: &mut Vec<ImageDocument>,
        before: &ChunkedMesh,
        after: ChunkedMesh,
    ) -> Result<ChunkedMesh, String> {
        let size = self.paint_area(textures)?;
        // Unpainted results still need usable coordinates for the next stroke.
        let (width, height) = size.unwrap_or((512, 512));
        let texels = u64::from(width) * u64::from(height);
        let layers = self
            .uv_layers
            .as_ref()
            .map_or(0, |d| d.stored_count() as u64);
        painting::memory::room_for(
            texels
                .saturating_mul(96)
                .saturating_add(layers.saturating_mul(4)),
        )
        .map_err(|e| format!("Cannot transfer the surface paint. {e}"))?;
        let (mesh, places) = crate::sculpt_mode::rebuild_layout(before, &after, (width, height))?;
        if size.is_none() {
            return Ok(mesh);
        }
        let places =
            places.ok_or("The earlier surface has no coordinates for transferring its paint")?;
        let size = (width, height);
        let moved = crate::mesh_edit::detached::Moved::All(size, places);
        self.transfer(textures, size, &moved)?;
        Ok(mesh)
    }
}

impl ProjectDocument {
    pub(super) fn sculpt_tools(
        &mut self,
        id: &str,
        actions: Vec<SculptAction>,
        signal: &Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(), String> {
        if actions.is_empty() {
            return Err("Supply at least one sculpt action".into());
        }
        let index = self.index_of(id)?;
        let o = Arc::make_mut(&mut self.objects[index]);
        let mut mesh = o.take_sculpt()?;
        let cancel = Cancel::from_signal(signal.clone());
        for (i, action) in actions.into_iter().enumerate() {
            let next = action
                .apply(&mesh, &cancel)
                .map_err(|e| format!("Sculpt action {i} failed. {e}"))?;
            mesh = if action.changes_layout() {
                o.rebuild(&mut self.textures, &mesh, next)?
            } else {
                next
            };
        }
        o.surface = Some(SurfaceDocument(mesh));
        // Materials follow the shape, so their maps have to be made again.
        if let Some(layers) = &mut o.uv_layers {
            let recipes = layers.recipes(|_| false);
            *layers = Arc::new(recipes);
        }
        Ok(())
    }

    pub(super) fn sculpt_surface(&self, id: &str) -> Result<Outcome, String> {
        let o = &self.objects[self.index_of(id)?];
        let mesh = o
            .surface
            .as_ref()
            .ok_or("Choose a sculpted surface or use geometry for a triangle mesh")?;
        let info = SculptInfo::from(&mesh.0);
        let s = mesh.0.surface();
        let faces = s
            .polygons()
            .faces
            .into_iter()
            .map(|face| match face {
                [a, b, c, u32::MAX] => SculptFace::Triangle([a, b, c]),
                quad => SculptFace::Quadrangle(quad),
            })
            .collect();
        let mask = if s.mask.is_empty() {
            vec![0.; s.positions.len()]
        } else {
            s.mask
        };
        Ok(Outcome::SculptSurface {
            surface: Box::new(SculptData {
                info,
                faces,
                mask,
                positions: s.positions.into_iter().map(Into::into).collect(),
                normals: s.normals.into_iter().map(Into::into).collect(),
                triangles: s.triangles,
                uvs: s.uvs.into_iter().map(|v| v.map(Into::into)).collect(),
            }),
        })
    }
}
