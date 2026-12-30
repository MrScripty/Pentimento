//! Sculpting an owned surface without input devices or a camera.
//!
//! Coordinates, normals and lengths are local to the mesh. A call returns
//! a complete new surface. Cancellation or a rejected request leaves the
//! source available for rendering and future edits.
use crate::{
    BrushInput, BrushPreset, Cancel, ChunkedMesh, Filter, FlowSettings, GuideCurve, LevelChange,
    MaskOperation, Operation, OperationError, Original, PipelineConfig, ReduceSettings,
    SculptingPipeline, StrokeModifiers, TessellationConfig, TessellationMode, flow_from,
    reduce_from, validate_sculpt_surface,
};
use glam::Vec3;
use serde::{Deserialize, Serialize};

fn full() -> f32 {
    1.
}

/// Position and outward normal in object space. Pressure defaults to full.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SculptSample"))]
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    #[serde(default = "full")]
    pub pressure: f32,
    #[serde(default)]
    pub timestamp_ms: u64,
}

impl Sample {
    fn input(&self) -> Result<BrushInput, OperationError> {
        let position = Vec3::from(self.position);
        let normal = Vec3::from(self.normal)
            .try_normalize()
            .ok_or_else(|| invalid("Supply a nonzero, finite brush normal"))?;
        if !position.is_finite() || !(0.0..=1.0).contains(&self.pressure) {
            return Err(invalid(
                "Use a finite brush position and pressure in [0, 1]",
            ));
        }
        Ok(BrushInput {
            position,
            normal,
            pressure: self.pressure,
            timestamp_ms: self.timestamp_ms,
        })
    }
}

/// One continuous stroke. Omit edge length to keep the existing topology.
/// Symmetry mirrors samples across the object's X, Y and Z planes.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SculptStroke"))]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    pub brush: BrushPreset,
    pub samples: Vec<Sample>,
    #[serde(default)]
    pub invert: bool,
    #[serde(default)]
    pub smooth: bool,
    #[serde(default)]
    pub symmetry: [bool; 3],
    pub edge_length: Option<f32>,
}

fn invalid(message: &str) -> OperationError {
    OperationError::Invalid(message.to_owned())
}
fn positive(n: f32) -> bool {
    n.is_finite() && n > 0.
}

impl Stroke {
    fn validate(&self) -> Result<PipelineConfig, OperationError> {
        let b = &self.brush;
        if self.samples.is_empty() || !self.samples.is_sorted_by_key(|s| s.timestamp_ms) {
            return Err(invalid("Supply sculpt samples in increasing time order"));
        }
        if !positive(b.radius)
            || ![b.strength, b.autosmooth, b.hardness, b.spacing]
                .into_iter()
                .all(|v| (0.0..=1.0).contains(&v))
        {
            return Err(invalid(
                "Use a positive radius and strength, smoothing, hardness and spacing in [0, 1]",
            ));
        }
        if self.edge_length.is_some_and(|v| !positive(v)) {
            return Err(invalid("Use a positive local edge length or omit it"));
        }
        // The brush interpolates a segment before it sends dabs to the
        // surface. Reject unrepresentable paths before that allocation.
        let mut prior = None;
        for sample in &self.samples {
            let at = sample.input()?.position;
            if let Some(from) = prior {
                let distance = at.distance(from);
                if !distance.is_finite() {
                    return Err(invalid("The brush path is too long"));
                }
                if b.spacing > 0. {
                    let dabs = distance as f64 / (b.spacing as f64 * b.radius as f64 * 0.5);
                    if dabs > (isize::MAX as usize / size_of::<crate::DabResult>()) as f64 {
                        return Err(invalid(
                            "Increase brush spacing or shorten the path to fit available address space",
                        ));
                    }
                    let bytes = size_of::<crate::DabResult>() as u64;
                    painting::memory::room_for((dabs.ceil() as u64).saturating_mul(bytes))
                        .map_err(OperationError::Memory)?;
                }
            }
            prior = Some(at);
        }
        Ok(PipelineConfig {
            tessellation_enabled: self.edge_length.is_some(),
            tessellation_config: TessellationConfig {
                mode: TessellationMode::Constant,
                target_length: self.edge_length.unwrap_or_default(),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    fn apply(&self, source: &ChunkedMesh, cancel: &Cancel) -> Result<ChunkedMesh, OperationError> {
        let config = self.validate()?;
        if config.tessellation_enabled && source.level_count() > 1 {
            return Err(invalid(
                "Keep fixed topology while sculpting a detail level",
            ));
        }
        let mut mesh = source.clone();
        let mut tool = SculptingPipeline::with_config(self.brush.clone(), config);
        tool.brush_engine.symmetry = self.symmetry;
        let modifiers = StrokeModifiers {
            invert: self.invert,
            smooth: self.smooth,
        };
        tool.begin_stroke_with(0, self.samples[0].input()?, modifiers);
        for sample in &self.samples {
            cancel.check()?;
            if let Some(e) = tool.process_input(sample.input()?, &mut mesh).rejected {
                return Err(OperationError::Invalid(e.to_string()));
            }
        }
        let result = tool.end_stroke(&mut mesh);
        if let Some(e) = result.rejected {
            return Err(OperationError::Invalid(e.to_string()));
        }
        if result.packets.is_empty() {
            return Err(invalid("No surface under the sculpt brush"));
        }
        Ok(mesh)
    }
}

/// A direction to follow during quadrangulation. Radius is in resulting edge lengths.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SculptGuide"))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guide {
    pub points: Vec<[f32; 3]>,
    pub radius: f32,
    pub strength: f32,
}

impl Guide {
    fn curve(&self) -> Result<GuideCurve, OperationError> {
        if self.points.len() < 2
            || !self.points.iter().flatten().all(|v| v.is_finite())
            || !positive(self.radius)
            || !(0.0..=1.0).contains(&self.strength)
        {
            return Err(invalid(
                "Give a guide two or more finite points, a positive radius and strength in [0, 1]",
            ));
        }
        Ok(GuideCurve {
            points: self.points.iter().copied().map(Vec3::from).collect(),
            radius: self.radius,
            strength: self.strength,
        })
    }
}

/// One atomic change to a sculpt surface. Detail levels are indexed from zero.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SculptAction"))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Stroke {
        stroke: Box<Stroke>,
    },
    Mask {
        operation: MaskOperation,
    },
    Filter {
        filter: Filter,
        amount: f32,
    },
    Level {
        change: LevelChange,
    },
    Subdivide,
    Symmetrize {
        axis: usize,
        positive: bool,
    },
    Remesh {
        faces: usize,
    },
    Reduce {
        keep: f32,
        #[serde(default)]
        quads: bool,
        deviation: Option<f32>,
    },
    Quadrangulate {
        #[serde(default)]
        settings: FlowSettings,
        #[serde(default)]
        guides: Vec<Guide>,
    },
}

impl Action {
    /// These may discard texture coordinates or put unrelated points on
    /// the same texel. A caller with painted surfaces should transfer them.
    /// Reducing keeps the coordinates, so paint stays where it is.
    pub fn changes_layout(&self) -> bool {
        matches!(
            self,
            Self::Remesh { .. } | Self::Symmetrize { .. } | Self::Quadrangulate { .. }
        )
    }

    /// Make a new surface, which has no detail levels.
    fn rebuilds(&self) -> bool {
        self.changes_layout() || matches!(self, Self::Reduce { .. } | Self::Subdivide)
    }

    pub fn apply(
        &self,
        source: &ChunkedMesh,
        cancel: &Cancel,
    ) -> Result<ChunkedMesh, OperationError> {
        cancel.check()?;
        if source.level_count() > 1 && self.rebuilds() {
            return Err(invalid(
                "Delete other detail levels explicitly or use a triangle copy before rebuilding",
            ));
        }
        let surface = match self {
            Self::Stroke { stroke } => stroke.apply(source, cancel)?,
            Self::Mask { operation } => Operation::Mask(*operation).apply(source)?,
            Self::Filter { filter, amount } => {
                if !(0.0..=1.0).contains(amount) {
                    return Err(invalid("Use a filter amount in [0, 1]"));
                }
                Operation::Filter {
                    filter: *filter,
                    amount: *amount,
                }
                .apply(source)?
            }
            Self::Level { change } => Operation::Level(*change).apply(source)?,
            Self::Subdivide => Operation::Subdivide.apply(source)?,
            Self::Symmetrize { axis, positive } => {
                if *axis > 2 {
                    return Err(invalid("Object axes X, Y and Z are numbered 0, 1 and 2"));
                }
                Operation::Symmetrize {
                    axis: *axis,
                    positive: *positive,
                }
                .apply(source)?
            }
            Self::Remesh { faces } => {
                if *faces == 0 {
                    return Err(invalid("Supply a positive target face count"));
                }
                crate::operations::room_for(Some(*faces))?;
                Operation::Remesh { faces: *faces }.apply_with_cancel(source, cancel)?
            }
            Self::Reduce {
                keep,
                quads,
                deviation,
            } => {
                if !positive(*keep)
                    || *keep > 1.
                    || deviation.is_some_and(|v| !positive(v) || v > 1.)
                {
                    return Err(invalid(
                        "Specify the fraction to keep and optional maximum deviation in (0, 1]",
                    ));
                }
                let settings = ReduceSettings {
                    keep: *keep,
                    quads: *quads,
                    deviation: *deviation,
                };
                reduce_from(&Original::of(source)?, &settings, cancel)?.mesh
            }
            Self::Quadrangulate { settings, guides } => {
                if !(0.0..=1.0).contains(&settings.adapt)
                    || !(0.0..=1.0).contains(&settings.curvature)
                    || !(1.0..=20.0).contains(&settings.largest)
                    || settings.deviation.is_some_and(|v| !positive(v) || v > 1.)
                {
                    return Err(invalid(
                        "Use curvature and adapt in [0, 1], largest in [1, 20] and optional deviation in (0, 1]",
                    ));
                }
                if settings.deviation.is_none() && !crate::FLOW_FACES.contains(&settings.faces) {
                    return Err(invalid(
                        "Supply at least 50 quadrangles and a representable face count",
                    ));
                }
                let guides = guides
                    .iter()
                    .map(Guide::curve)
                    .collect::<Result<Vec<_>, _>>()?;
                flow_from(&Original::of(source)?, settings, &guides, cancel)?.mesh
            }
        };
        cancel.check()?;
        validate_sculpt_surface(&surface).map_err(|e| invalid(&e.to_string()))?;
        Ok(surface)
    }
}
