//! Render a connected MaterialX surface in the intersection shader. A compiled
//! document owns only reachable instructions and their explicitly bound images.
//! Graph evaluation does not parse XML, allocate on the heap or open files.
//!
//! Supported inputs cover Standard Surface base, metalness, specular color,
//! weight, roughness and IOR, transmission weight and color, coat weight
//! and roughness, sheen weight, normal, emission and opacity. Unlit takes
//! emission, emission color and opacity. Other lobes can appear only as
//! explicit neutral literals from the standard definitions.
//!
//! See [graph] for graph and type resolution and `materialx/nodes.rs` for the
//! supported operations, including arithmetic, channel selection, numeric
//! blends, comparisons, color adjustments, UV transforms, procedural
//! patterns, image sampling, geometric inputs and tangent-space normals.
//! A scalar is broadcast to all lanes. Nonfinite intermediate components
//! become zero so singular operations stay local to a sample.
use super::{Geometry, Hit, Vec2, Vec3, Vec4};
use crate::{
    ColorSpace,
    bsdf::Rough,
    color::{SourceSpace, srgb_to_linear},
};
use image::DynamicImage;
use painting::SurfacePoint;
use std::{collections::HashMap, sync::Arc};

#[cfg(all(feature = "gpu", not(target_arch = "wasm32")))]
pub(crate) mod card;
mod displacement;
pub(crate) use displacement::Originals;
mod graph;
pub use graph::MaterialXLight;
#[path = "materialx/image.rs"]
mod managed_image;
pub use managed_image::MaterialImage;
mod noise;
mod patterns;
#[cfg(test)]
mod tests;
mod texture;

/// A compiled MaterialX 1.38/1.39 surface or homogeneous volume for offline rendering.
///
/// Supports subsets of Standard Surface, unlit, OpenPBR, glTF PBR, USD
/// Preview Surface, Disney Principled and generic BSDF/EDF surface graphs.
/// See docs/materialx-coverage.md for the scope and reproducible probes.
/// Unsupported reachable operations fail at compile time. The
/// selected surface replaces the object's previous material on every ray.
///
/// Local nodegraph definitions may bind typed interface inputs, use literal
/// defaults and expose multiple numeric outputs. Up to 16 nested definitions,
/// 32 aliases per port, 1024 expanded nodes and 512 numeric registers are
/// supported per program. Material displacement moves existing vertices when
/// bound. Volume terminals assign static coefficients to a closed convex
/// boundary. No external includes, executable code or custom closures.
#[derive(Clone)]
pub struct MaterialX(Arc<Program>);

type Images = HashMap<String, MaterialImage>;

/// A per-object MaterialX geometry property. RGB components are scene-linear
/// Rec.709. Vector, scalar and alpha components are unmodified data.
/// Filenames select explicitly supplied images. They never open files.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub enum GeometryProperty {
    String(String),
    Filename(String),
    Boolean(bool),
    Integer(i32),
    Float(f32),
    Vector2([f32; 2]),
    Vector3([f32; 3]),
    Vector4([f32; 4]),
    Color3([f32; 3]),
    Color4([f32; 4]),
}

impl MaterialX {
    /// Maximum UTF-8 XML document length. The parser also limits XML nodes
    /// and the amount of work each intersection may perform.
    pub const MAX_XML_BYTES: usize = 4 * 1024 * 1024;

    /// Compile an image-free document. Omit the name for a single material.
    pub fn parse(xml: &str, material: Option<&str>) -> Result<Self, String> {
        Self::with_images(xml, material, &HashMap::new())
    }

    /// Resolve image nodes by literal filename (including any MaterialX
    /// fileprefix) in the supplied map. A single `<UDIM>` token selects concrete
    /// keys numbered 1001 through 9999 in ten columns. At least one tile must
    /// exist. Missing tiles and constant-mode borders use the image default.
    /// The caller owns file access and decoding. Color inputs default to
    /// linear Rec.709. Labels on a literal, filename or ancestor can select
    /// sRGB, Display P3, Rec.2020, Adobe RGB, their linear variants,
    /// ACEScg (AP1), ACES2065-1 (AP0), or raw channels. RGB is
    /// converted to the render working space before graph operations.
    /// Alpha, scalar and vector inputs always remain data.
    pub fn with_images(
        xml: &str,
        material: Option<&str>,
        images: &HashMap<String, Arc<DynamicImage>>,
    ) -> Result<Self, String> {
        let images = images
            .iter()
            .map(|(key, image)| {
                (
                    key.clone(),
                    MaterialImage::inline(image.clone(), false, false),
                )
            })
            .collect();
        Self::with_managed_images(xml, material, &images)
    }

    /// Compile against supplied images with per-file source profiles.
    pub fn with_managed_images(
        xml: &str,
        material: Option<&str>,
        images: &HashMap<String, MaterialImage>,
    ) -> Result<Self, String> {
        Self::with_bindings(xml, material, images, &HashMap::new())
    }

    /// Compile for one object using typed uniform geometry properties. Values
    /// are copied into the compiled graph. Unbound properties use the node's
    /// default input, which may itself be a spatially varying graph.
    pub fn with_bindings(
        xml: &str,
        material: Option<&str>,
        images: &HashMap<String, MaterialImage>,
        properties: &HashMap<String, GeometryProperty>,
    ) -> Result<Self, String> {
        graph::compile(xml, material, images, properties)
            .map(|program| Self(Arc::new(program)))
            .map_err(|error| format!("MaterialX: {error}"))
    }

    pub(crate) fn volume_only(&self) -> bool {
        self.0.medium.is_some()
    }

    pub(crate) fn medium(
        &self,
        space: ColorSpace,
    ) -> Result<Option<crate::volume::Medium>, String> {
        self.0
            .medium
            .as_ref()
            .map(|medium| medium.evaluate(space))
            .transpose()
    }

    pub(super) fn can_emit(&self) -> bool {
        let program = &self.0;
        program.surfaces().any(|surface| {
            let weight = &program.code[surface.emission].op;
            let color = &program.code[surface.emission_color].op;
            !matches!(weight, Op::Literal(v) if v.x <= 0.)
                && !matches!(color, Op::Literal(v) | Op::Color(v, _) if v.truncate() == Vec3::ZERO)
        })
    }

    pub(super) fn requires_uv(&self) -> bool {
        self.0
            .code
            .iter()
            .chain(self.0.displacement.iter().flat_map(|d| &d.code))
            .any(|op| matches!(op.op, Op::Uv | Op::NormalMap(..) | Op::Tangent { .. }))
    }

    pub(super) fn hit(
        &self,
        object: &Geometry,
        (point, moment): (&SurfacePoint, f32),
        normal: Vec3,
        entering: bool,
        working_space: ColorSpace,
        view: Vec3,
    ) -> Hit {
        let sample = Sample {
            object,
            point,
            normal,
            seconds: object.seconds,
            moment,
            working_space,
            view,
        };
        if self.0.code.len() <= 64 {
            self.0.shade(&sample, entering, &mut [Vec4::ZERO; 64])
        } else {
            self.0
                .shade(&sample, entering, &mut [Vec4::ZERO; MAX_REGISTERS])
        }
    }
}

// Includes literals and synthesized inputs. Each register file takes 8 KiB.
// A single height derivative may use one extra file for neighboring samples.
const MAX_REGISTERS: usize = 512;
const LUMINANCE: Vec3 = Vec3::new(0.2722287, 0.6740818, 0.0536895);
type Slot = usize;

struct Program {
    code: Vec<Instruction>,
    sides: Vec<Side>,
    /// See [`Hit::patchy`].
    patchy: bool,
    displacement: Option<Displacement>,
    medium: Option<graph::MediumGraph>,
}

struct Displacement {
    code: Vec<Instruction>,
    offset: Slot,
}

#[derive(Clone, Copy)]
struct Diffuse {
    model: Rough,
    roughness: Slot,
    standalone: bool,
}

/// Fibers on top: how many, their color, their roughness and one of the two models.
#[derive(Clone, Copy)]
struct Fuzz {
    amount: Slot,
    color: Slot,
    roughness: Slot,
    zeltner: bool,
}

/// Surfaces of which each place shows one with this chance, such as the two of a mixture.
/// Without one, it is the only side.
#[derive(Clone)]
struct Side {
    chance: Option<Slot>,
    parts: Vec<Part>,
}

/// Whether a mixture has glass at some places.
fn is_patchy(sides: &[Side], code: &[Instruction]) -> bool {
    let mut parts = sides.iter().flat_map(|s| &s.parts);
    parts.clone().count() > 1
        && parts.any(|p| !matches!(code[p.surface.transmission].op, Op::Literal(v) if v.x <= 0.))
}

/// Each part adds its light times its weight. They share coverage and emission.
#[derive(Clone)]
struct Part {
    surface: Surface,
    weight: Option<Slot>,
}

impl From<Surface> for Vec<Side> {
    fn from(surface: Surface) -> Self {
        vec![Side {
            chance: None,
            parts: vec![Part {
                surface,
                weight: None,
            }],
        }]
    }
}

#[derive(Clone, Default)]
struct Surface {
    diffuse: Option<Diffuse>,
    specular_f0: Option<Slot>,
    unlit: bool,
    base: Slot,
    color: Slot,
    metalness: Slot,
    specular: Slot,
    specular_color: Slot,
    roughness: Slot,
    ior: Slot,
    transmission: Slot,
    transmission_color: Slot,
    coat: Slot,
    coat_roughness: Slot,
    fuzz: Option<Fuzz>,
    emission: Slot,
    emission_color: Slot,
    opacity: Slot,
    occlusion: Option<Slot>,
    normal: Option<Slot>,
    /// Both widths of a stretched highlight, and the direction of the first in the world.
    stretch: Option<[Slot; 2]>,
    /// Thickness in nanometres, index and part of the surface that the film covers.
    film: Option<[Slot; 3]>,
    /// As in glTF: 20 divided by the Abbe number.
    dispersion: Option<Slot>,
    /// Part of the diffuse light that spreads below the surface, and how far each color goes
    /// in metres, as the width of the profile in below.rs.
    below: Option<[Slot; 2]>,
    /// The color of light that passes, where the whole body is as thin as a leaf.
    leaf: Option<Slot>,
    /// Glass without its reflection.
    clear: bool,
}

struct Sample<'a> {
    object: &'a Geometry,
    point: &'a SurfacePoint,
    normal: Vec3,
    seconds: f32,
    /// See [`Hit::moment`].
    moment: f32,
    working_space: ColorSpace,
    /// Towards the viewer.
    view: Vec3,
}

impl Sample<'_> {
    /// The place of the object at the moment.
    fn frame(&self) -> glam::Affine3A {
        let Geometry {
            world_from_local: first,
            later_frames: later,
            ..
        } = self.object;
        if later.is_empty() {
            return *first;
        }
        let (step, part) = painting::step_of(self.moment, later.len());
        let from = if step == 0 { first } else { &later[step - 1] };
        glam::Affine3A {
            matrix3: from.matrix3 * (1. - part) + later[step].matrix3 * part,
            translation: from.translation * (1. - part) + later[step].translation * part,
        }
    }

    /// An even number that belongs to the place and the direction of view.
    fn chance(&self) -> f32 {
        let of = |v: Vec3, k: [u32; 3]| {
            let bits = v.to_array().map(f32::to_bits);
            bits[0].wrapping_mul(k[0]) ^ bits[1].wrapping_mul(k[1]) ^ bits[2].wrapping_mul(k[2])
        };
        let mut h = of(self.point.position, [0x8da6_b343, 0xd816_3841, 0xcb1a_b31f])
            .wrapping_add(of(self.view, [0x9e37_79b1, 0x85eb_ca77, 0xc2b2_ae3d]));
        for factor in [0x85eb_ca6b, 0xc2b2_ae35] {
            h = (h ^ h >> 16).wrapping_mul(factor);
        }
        ((h ^ h >> 16) >> 8) as f32 * (-24f32).exp2()
    }
}

struct Instruction {
    op: Op,
    width: usize,
}

enum TransformKind {
    Point,
    Vector,
    Normal,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Encoding {
    Raw,
    Srgb,
    Linear(ColorSpace),
    Assigned(SourceSpace),
    Associated(SourceSpace),
}

impl Encoding {
    // Explicit file labels retain their own primaries even when the EXR
    // header disagrees. Raw color, vectors and masks remain byte-for-byte data.
    fn associated(self) -> Self {
        match self {
            Self::Raw => Self::Raw,
            Self::Srgb => Self::Associated(SourceSpace::Srgb),
            Self::Linear(ColorSpace::Rec709) => Self::Associated(SourceSpace::LinearRec709),
            Self::Linear(ColorSpace::AcesCg) => Self::Associated(SourceSpace::AcesCg),
            Self::Linear(ColorSpace::Aces2065_1) => Self::Associated(SourceSpace::Aces2065_1),
            Self::Assigned(space) | Self::Associated(space) => Self::Associated(space),
        }
    }

    // Decode transfer functions once at compile time for literals and
    // before interpolation for texture samples. Alpha is always linear.
    fn linearize(self, value: Vec4) -> (Vec4, Option<ColorSpace>) {
        match self {
            Self::Raw => (value, None),
            Self::Linear(space) => (value, Some(space)),
            Self::Associated(space) => {
                let rgb = pentimento_color::unassociate_rgb(value.truncate(), value.w);
                (
                    space.to_acescg(rgb).extend(value.w),
                    Some(ColorSpace::AcesCg),
                )
            }
            Self::Assigned(space) => (
                space.to_acescg(value.truncate()).extend(value.w),
                Some(ColorSpace::AcesCg),
            ),
            Self::Srgb => (
                value.truncate().map(srgb_to_linear).extend(value.w),
                Some(ColorSpace::Rec709),
            ),
        }
    }
}

fn convert_color(value: Vec4, src: ColorSpace, dst: ColorSpace) -> Vec4 {
    if src == dst {
        value
    } else {
        (src.transform_to(dst) * value.truncate()).extend(value.w)
    }
}

/// A formula for the processor, and the same one in the language of the graphics card. Its
/// inputs are called `a`, `b` and `c` there.
#[derive(Clone, Copy)]
struct Twin<F> {
    run: F,
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    card: &'static str,
}

fn one(run: fn(Vec4) -> Vec4, card: &'static str) -> Twin<fn(Vec4) -> Vec4> {
    Twin { run, card }
}

fn two(run: fn(Vec4, Vec4) -> Vec4, card: &'static str) -> Twin<fn(Vec4, Vec4) -> Vec4> {
    Twin { run, card }
}

fn three(
    run: fn(Vec4, Vec4, Vec4) -> Vec4,
    card: &'static str,
) -> Twin<fn(Vec4, Vec4, Vec4) -> Vec4> {
    Twin { run, card }
}

fn test(run: fn(Vec4, Vec4) -> bool, card: &'static str) -> Twin<fn(Vec4, Vec4) -> bool> {
    Twin { run, card }
}

enum Op {
    Literal(Vec4),
    Color(Vec4, ColorSpace),
    Uv,
    Position {
        world: bool,
    },
    Normal {
        world: bool,
    },
    Transform(Slot, TransformKind, bool),
    NormalMap(Slot, Slot),
    Hex(Box<graph::hex::Hex>),
    Blur(Slot, Slot, bool),
    Height(Slot, Slot, Slot, Box<[Slot]>),
    Gradient(graph::procedural::Gradient),
    Unified(graph::procedural::Unified),
    Matrix(graph::matrix::Matrix, bool),
    Reserved,
    Determinant(Slot),
    TransformMatrix(Slot, Slot, Vec4),
    VertexColor,
    Tangent {
        world: bool,
        bitangent: bool,
    },
    /// Towards the viewer in the world.
    View,
    /// Along the first texture coordinate in the world, or level without any.
    Grain,
    Time,
    Image(texture::Texture, Slot, Slot),
    Unary(Slot, Twin<fn(Vec4) -> Vec4>),
    Binary(Slot, Slot, Twin<fn(Vec4, Vec4) -> Vec4>),
    Ternary(Slot, Slot, Slot, Twin<fn(Vec4, Vec4, Vec4) -> Vec4>),
    Select(Slot, Slot, Slot, Slot, Twin<fn(Vec4, Vec4) -> bool>),
    Switch(Slot, Box<[Slot; 10]>),
    Combine([Slot; 4]),
    Swizzle(Slot, [usize; 4]),
    Checker(Slot, Slot, Slot, Slot, Slot),
    Place(Slot, Slot, Slot, Slot, Slot, bool),
    Pattern {
        shape: patterns::Pattern,
        coords: Slot,
        size: Slot,
        tiled: bool,
        staggered: bool,
    },
    Worley {
        coords: Slot,
        jitter: Slot,
        volume: bool,
        solid: bool,
        scalar: bool,
    },
    Noise {
        volume: bool,
        channels: usize,
        fractal: bool,
        coords: Slot,
        amplitude: Slot,
        pivot: Slot,
        octaves: usize,
        lacunarity: Slot,
        diminish: Slot,
    },
}

fn xy(v: Vec4) -> Vec2 {
    v.truncate().truncate()
}

fn pair(v: Vec2) -> Vec4 {
    v.extend(0.).extend(0.)
}

impl Op {
    fn eval(&self, sample: Option<&Sample>, working_space: ColorSpace, r: &[Vec4]) -> Option<Vec4> {
        Some(match *self {
            Self::Hex(ref hex) => hex.eval(r, working_space),
            Self::Gradient(ref gradient) => gradient.eval(r),
            Self::Unified(ref unified) => unified.eval(r),
            Self::Literal(v) => v,
            Self::Color(v, src) => convert_color(v, src, working_space),
            Self::Uv => pair(sample?.object.surface.uv(sample?.point).unwrap_or_default()),
            Self::Position { world } => {
                let sample = sample?;
                let p = if world {
                    sample.point.position
                } else {
                    let back = sample.frame().inverse();
                    back.transform_point3(sample.point.position)
                };
                p.extend(0.)
            }
            Self::Normal { world } => {
                let sample = sample?;
                let n = if world {
                    sample.normal
                } else {
                    (sample.frame().matrix3.transpose() * sample.normal).normalize_or_zero()
                };
                n.extend(0.)
            }
            Self::Transform(v, ref kind, to_world) => {
                let frame = sample?.frame();
                let affine = if to_world { frame } else { frame.inverse() };
                let input = r[v].truncate();
                let result = match kind {
                    TransformKind::Point => affine.transform_point3(input),
                    TransformKind::Vector => affine.transform_vector3(input),
                    TransformKind::Normal => {
                        (affine.matrix3.inverse().transpose() * input).normalize_or_zero()
                    }
                };
                result.extend(0.)
            }
            Self::NormalMap(v, scale) => {
                let Sample {
                    object,
                    point,
                    normal,
                    moment,
                    ..
                } = *sample?;
                let n = graph::filters::decode_normal(r[v], r[scale]);
                object
                    .mapped_normal(point.face, normal, n, false, moment)
                    .unwrap_or(normal)
                    .extend(0.)
            }
            Self::Tangent { world, bitangent } => {
                let Sample {
                    object,
                    point,
                    normal,
                    moment,
                    ..
                } = *sample?;
                let axis = if bitangent { Vec3::Y } else { Vec3::X };
                let tangent = object
                    .mapped_normal(point.face, normal, axis, false, moment)
                    .unwrap_or(Vec3::ZERO);
                let vector = if world {
                    tangent
                } else {
                    (sample?.frame().inverse())
                        .transform_vector3(tangent)
                        .normalize_or_zero()
                };
                vector.extend(0.)
            }
            Self::Determinant(slot) => Vec4::splat(graph::matrix::load(r, slot).determinant()),
            Self::TransformMatrix(matrix, input, axis) => {
                graph::matrix::load(r, matrix) * (r[input] + axis)
            }
            Self::Height(..) | Self::Blur(..) => unreachable!("filters need upstream instructions"),
            Self::Matrix(..) | Self::Reserved => unreachable!("matrix results occupy four slots"),
            Self::VertexColor => {
                let Sample { object, point, .. } = *sample?;
                if object.colors.is_empty() {
                    return Some(Vec4::ONE);
                }
                let [a, b, c] = object
                    .surface
                    .render_corners(point.face)
                    .map(|i| Vec4::from_array(object.colors[i as usize]));
                let w = point.barycentric;
                convert_color(
                    a * w.x + b * w.y + c * w.z,
                    ColorSpace::Rec709,
                    working_space,
                )
            }
            Self::View => sample?.view.extend(0.),
            Self::Grain => {
                let sample = sample?;
                let along =
                    (sample.object).grain(sample.point.face, sample.normal, 0., sample.moment);
                along.extend(0.)
            }
            Self::Time => Vec4::splat(sample?.seconds),
            Self::Image(ref image, uv, default) => {
                image.sample(xy(r[uv]), r[default], working_space)
            }
            Self::Unary(a, f) => (f.run)(r[a]),
            Self::Binary(a, b, f) => (f.run)(r[a], r[b]),
            Self::Ternary(a, b, c, f) => (f.run)(r[a], r[b], r[c]),
            Self::Select(a, b, t, f, test) => {
                if (test.run)(r[a], r[b]) {
                    r[t]
                } else {
                    r[f]
                }
            }
            // The library uses successive strict upper bounds. Negative
            // selectors therefore choose in1 and values >= 10 select zero.
            Self::Switch(which, ref choices) => choices
                .get(r[which].x as usize)
                .map_or(Vec4::ZERO, |&slot| r[slot]),
            Self::Combine(slots) => Vec4::from_array(slots.map(|i| r[i].x)),
            Self::Swizzle(i, channels) => {
                let v = r[i];
                let table = [v.x, v.y, v.z, v.w, 0., 1.];
                Vec4::from_array(channels.map(|c| table[c]))
            }
            Self::Checker(uv, tiling, offset, a, b) => {
                let p = xy(r[uv] * r[tiling] - r[offset]).floor();
                if (p.x + p.y).rem_euclid(2.) == 1. {
                    r[a]
                } else {
                    r[b]
                }
            }
            Self::Place(uv, pivot, scale, rotate, offset, trs) => {
                let p = xy(r[uv] - r[pivot]);
                let angle = -r[rotate].x.to_radians();
                let p = if trs {
                    (p - xy(r[offset])).rotate_angle(angle) / xy(r[scale])
                } else {
                    (p / xy(r[scale])).rotate_angle(angle) - xy(r[offset])
                };
                pair(p + xy(r[pivot]))
            }
            Self::Pattern {
                ref shape,
                coords,
                size,
                tiled,
                staggered,
            } => shape.sample(xy(r[coords]), r[size].x, tiled, staggered),
            Self::Worley {
                coords,
                jitter,
                volume,
                solid,
                scalar,
            } => patterns::worley(r[coords].truncate(), r[jitter].x, volume, solid, scalar),
            Self::Noise {
                volume,
                channels,
                fractal,
                coords,
                amplitude,
                pivot,
                octaves,
                lacunarity,
                diminish,
            } => {
                noise::field(
                    r[coords].truncate(),
                    volume,
                    channels,
                    octaves,
                    r[lacunarity].x,
                    r[diminish].x,
                    fractal,
                ) * r[amplitude]
                    + r[pivot]
            }
        })
    }
}

impl Program {
    fn evaluate(code: &[Instruction], sample: &Sample, registers: &mut [Vec4]) {
        Self::run(code, Some(sample), sample.working_space, registers)
            .expect("sample provides all geometric inputs");
    }

    fn uniform(code: &[Instruction], space: ColorSpace) -> Result<Vec<Vec4>, String> {
        let mut values = vec![Vec4::ZERO; code.len()];
        Self::run(code, None, space, &mut values).ok_or(
            "lights and volumes require finite, static inputs independent of surface geometry",
        )?;
        Ok(values)
    }

    fn run(
        code: &[Instruction],
        sample: Option<&Sample>,
        space: ColorSpace,
        registers: &mut [Vec4],
    ) -> Option<()> {
        for (i, op) in code.iter().enumerate() {
            let finite = |x: f32| if x.is_finite() { x } else { 0. };
            let value = match &op.op {
                Op::Matrix(expression, small) => {
                    let m = expression.eval(&registers[..i]);
                    let columns = [
                        m.x_axis,
                        m.y_axis,
                        m.z_axis,
                        if *small { Vec4::W } else { m.w_axis },
                    ];
                    if sample.is_none() && columns.iter().any(|v| !v.is_finite()) {
                        return None;
                    }
                    registers[i..i + 4].copy_from_slice(&columns.map(|v| v.map(finite)));
                    continue;
                }
                Op::Reserved => continue,
                Op::Blur(input, size, gaussian) => {
                    let radius = registers[*size].x;
                    if radius <= 0. {
                        registers[*input]
                    } else {
                        graph::filters::blur(
                            &code[*input],
                            &registers[..i],
                            radius,
                            *gaussian,
                            space,
                        )
                    }
                }
                Op::Height(input, uv, scale, images) => graph::filters::height(
                    &code[..i],
                    sample?,
                    &registers[..i],
                    *input,
                    *uv,
                    *scale,
                    images,
                ),
                op => op.eval(sample, space, &registers[..i])?,
            };
            // Scalars broadcast in mixed-type operations. Unused vector lanes
            // must be zero for geometry operations such as normalize and dot.
            let value = match op.width {
                1 => Vec4::splat(value.x),
                2 => pair(xy(value)),
                3 => value.with_w(0.),
                _ => value,
            };
            // Singular math (e.g. divide by zero) must not poison an entire pixel.
            if sample.is_none() && !value.is_finite() {
                return None;
            }
            registers[i] = value.map(finite);
        }
        Some(())
    }

    fn surfaces(&self) -> impl Iterator<Item = &Surface> {
        self.sides
            .iter()
            .flat_map(|s| s.parts.iter().map(|p| &p.surface))
    }

    /// The surface that stands for all of a mixture here, and what it counts for.
    fn pick(&self, sample: &Sample, registers: &[Vec4]) -> (&Surface, Vec3) {
        if let [Side { parts, .. }] = &self.sides[..]
            && let [
                Part {
                    surface,
                    weight: None,
                },
            ] = &parts[..]
        {
            return (surface, Vec3::ONE);
        }
        // What is left of the number after each choice is as even as before.
        let mut left = sample.chance();
        let mut choose = |odds: &mut dyn Iterator<Item = f32>, total: f32| {
            left *= total;
            let mut chosen = 0;
            for (i, p) in odds.enumerate().filter(|(_, p)| *p > 0.) {
                chosen = i;
                if left < p {
                    left /= p;
                    break;
                }
                left -= p;
            }
            chosen
        };
        let chance = |s: &Side| s.chance.map_or(1., |i| registers[i].x.max(0.));
        let side = &self.sides[choose(
            &mut self.sides.iter().map(chance),
            self.sides.iter().map(chance).sum(),
        )];
        let weight = |p: &Part| {
            p.weight
                .map_or(Vec3::ONE, |i| registers[i].truncate().max(Vec3::ZERO))
        };
        let odds = |p: &Part| weight(p).max_element();
        let total: f32 = side.parts.iter().map(odds).sum();
        let part = &side.parts[choose(&mut side.parts.iter().map(odds), total)];
        (
            &part.surface,
            weight(part) * (total / odds(part).max(f32::MIN_POSITIVE)),
        )
    }

    fn shade(&self, sample: &Sample, entering: bool, registers: &mut [Vec4]) -> Hit {
        Self::evaluate(&self.code, sample, registers);
        let (s, share) = self.pick(sample, registers);
        let factor = |i: Slot| registers[i].x.clamp(0., 1.);
        let color = |i: Slot| registers[i].truncate().clamp(Vec3::ZERO, Vec3::ONE);
        let ior = registers[s.ior].x.max(1.);
        let f0 = ((ior - 1.) / (ior + 1.)).powi(2);
        let normal = s
            .normal
            .and_then(|i| registers[i].truncate().try_normalize())
            .filter(|n| n.dot(sample.normal) > 0.)
            .unwrap_or(sample.normal);
        let opacity = color(s.opacity).dot(LUMINANCE).clamp(0., 1.);
        let (stretch, roughness) = match s.stretch {
            Some([widths, along]) => {
                let (stretch, roughness) = crate::bsdf::Stretch::from_widths(
                    registers[along].truncate(),
                    xy(registers[widths]),
                );
                (Some(stretch), roughness)
            }
            None => (None, factor(s.roughness)),
        };
        let dielectric_f0 = s.specular_f0.map_or_else(
            || color(s.specular_color) * (factor(s.specular) * f0),
            color,
        );
        let metal_f0 = color(s.color) * factor(s.base);
        let film = s.film.and_then(|[thickness, ior, share]| {
            crate::bsdf::Film::new(
                registers[thickness].x,
                registers[ior].x.max(1.),
                dielectric_f0,
                metal_f0,
                sample.working_space.from_rec709(),
            )
            .map(|film| film.covering(factor(share), [dielectric_f0, metal_f0]))
        });
        Hit {
            object: sample.object.index,
            sheet: s.leaf.map_or((0., Vec3::ZERO), |i| (1., color(i))),
            share,
            clear: s.clear,
            patchy: self.patchy,
            below: s
                .below
                .filter(|_| opacity >= 1.)
                .and_then(|[share, width]| {
                    let share = factor(share) * (1. - factor(s.transmission));
                    crate::below::Below::spread(share, registers[width].truncate())
                }),
            hair: None,
            offset_normal: Vec3::ZERO,
            light_cosine: 0.,
            moment: sample.moment,
            unlit: s.unlit,
            position: sample.point.position,
            normal: if entering { normal } else { -normal },
            entering,
            opacity,
            two_sided: true,
            occlusion: s.occlusion.map_or(1., factor),
            ior,
            diffuse_bsdf: s.diffuse.map(|d| crate::bsdf::Diffuse {
                model: d.model,
                roughness: factor(d.roughness),
                standalone: d.standalone,
            }),
            dielectric_f0,
            glass: factor(s.transmission),
            transmission_color: color(s.transmission_color),
            coat: factor(s.coat),
            coat_roughness: factor(s.coat_roughness),
            sheen: 0.,
            fuzz: s.fuzz.map(|f| crate::bsdf::Fuzz {
                amount: factor(f.amount),
                color: color(f.color),
                roughness: factor(f.roughness),
                zeltner: f.zeltner,
            }),
            color: metal_f0,
            emission: registers[s.emission_color].truncate() * registers[s.emission].x.max(0.),
            metallic: factor(s.metalness),
            roughness,
            stretch,
            film,
            dispersion: s.dispersion.map_or(0., |i| registers[i].x.max(0.)),
        }
    }
}
