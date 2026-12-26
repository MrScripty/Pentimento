//! Lines drawn on the sculpted object. The edges of a remesh to four-sided faces
//! follow them.
//!
//! A guide is drawn by the same strokes that sculpt, so both routes of pointer input
//! work for it. Guides belong to the object: its entity keeps them after sculpt mode
//! and they are saved with the project. They have a history of their own, which undo
//! and redo use while guides are drawn.

use super::{SculptState, SculptingData};
use bevy::gizmos::config::GizmoLineConfig;
use bevy::gizmos::retained::Gizmo;
use bevy::prelude::*;
use pentimento_ipc::SculptGuideInfo;
use rayon::prelude::*;
use sculpting::{BrushInput, ChunkedMesh, Displacement, GuideCurve};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Bounds of what a project may hold and a session may collect.
const MAX_GUIDES: usize = 512;
const MAX_LINES: usize = 64;
const MAX_POINTS: usize = 4096;
/// Steps of the history.
const MAX_STEPS: usize = 100;
/// Points of a finished line at most; a long one needs no more.
const FINE_POINTS: f32 = 400.0;

/// A place on the surface and the direction it faces there, in the space of the mesh.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(from = "[[f32; 3]; 2]", into = "[[f32; 3]; 2]")]
pub(crate) struct GuidePoint {
    pub(super) at: Vec3,
    normal: Vec3,
}

impl From<[[f32; 3]; 2]> for GuidePoint {
    fn from([at, normal]: [[f32; 3]; 2]) -> Self {
        Self {
            at: at.into(),
            normal: normal.into(),
        }
    }
}

impl From<GuidePoint> for [[f32; 3]; 2] {
    fn from(point: GuidePoint) -> Self {
        [point.at.into(), point.normal.into()]
    }
}

/// What one stroke drew: a line, or several if it left the object in between, and
/// their mirror images.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Guide {
    pub(super) lines: Vec<Vec<GuidePoint>>,
}

/// The guides of an object outside of a sculpt session.
#[derive(Component, Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct SculptGuides(pub(super) Vec<Guide>);

impl SculptGuides {
    /// Check guides read from a file.
    pub fn validate(&self) -> Result<(), String> {
        let sound = |point: &GuidePoint| {
            point.at.is_finite()
                && point.at.abs().max_element() < 1e9
                && point.normal.is_finite()
                && (point.normal.length() - 1.0).abs() < 0.01
        };
        let whole = |line: &Vec<GuidePoint>| {
            (2..=MAX_POINTS).contains(&line.len()) && line.iter().all(sound)
        };
        let valid = self.0.len() <= MAX_GUIDES
            && self.0.iter().all(|guide| {
                (1..=MAX_LINES).contains(&guide.lines.len()) && guide.lines.iter().all(whole)
            });
        valid
            .then_some(())
            .ok_or_else(|| "Invalid guides on a sculpted object".into())
    }
}

/// A stroke in progress.
enum Open {
    Draw(Guide),
    /// Guides before the first one was removed.
    Erase(Vec<Guide>),
}

/// The guides of the sculpted object while it is sculpted.
#[derive(Default)]
pub(crate) struct GuideSession {
    pub(super) guides: Vec<Guide>,
    /// Strokes draw guides instead of sculpting.
    drawing: bool,
    open: Option<Open>,
    undo: Vec<Vec<Guide>>,
    redo: Vec<Vec<Guide>>,
    /// Counts everything that is shown or reported.
    revision: u64,
    /// Published geometry on which the guides lie.
    lies_on: u64,
    /// Changed since the entity got its copy.
    unsaved: bool,
    shown: Option<Shown>,
}

struct Shown {
    revision: u64,
    /// Painted height that moved the surface below them.
    displacement: Option<Arc<Displacement>>,
    entity: Entity,
}

impl GuideSession {
    pub fn starting_with(saved: Option<&SculptGuides>) -> Self {
        Self {
            guides: saved.map(|saved| saved.0.clone()).unwrap_or_default(),
            ..default()
        }
    }

    pub fn is_drawing(&self) -> bool {
        self.drawing
    }

    pub fn is_stroke_active(&self) -> bool {
        self.open.is_some()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn info(&self) -> SculptGuideInfo {
        SculptGuideInfo {
            count: self.guides.len(),
            drawing: self.drawing,
        }
    }

    /// Steps that can be undone and done again.
    pub fn steps(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }

    pub fn set_drawing(&mut self, enabled: bool) {
        self.revision += u64::from(self.drawing != enabled);
        self.drawing = enabled;
    }

    /// Replace the guides as one step of their history.
    fn change(&mut self, guides: Vec<Guide>) {
        let old = std::mem::replace(&mut self.guides, guides);
        self.record(old);
    }

    fn record(&mut self, old: Vec<Guide>) {
        if self.undo.len() == MAX_STEPS {
            self.undo.remove(0);
        }
        self.undo.push(old);
        self.redo.clear();
        self.touch();
    }

    fn touch(&mut self) {
        self.revision += 1;
        self.unsaved = true;
    }

    pub fn restore(&mut self, redo: bool) {
        let (from, to) = match redo {
            true => (&mut self.redo, &mut self.undo),
            false => (&mut self.undo, &mut self.redo),
        };
        if let Some(guides) = from.pop() {
            to.push(std::mem::replace(&mut self.guides, guides));
            // The surface may have changed since.
            self.lies_on = u64::MAX;
            self.touch();
        }
    }

    pub fn remove_last(&mut self) {
        if let Some((_, rest)) = self.guides.split_last() {
            self.change(rest.to_vec());
        }
    }

    pub fn clear(&mut self) {
        if !self.guides.is_empty() {
            self.change(Vec::new());
        }
    }

    /// Begin a stroke that draws a guide, or removes the ones it comes close to.
    pub fn begin(&mut self, input: BrushInput, erase: bool, reach: f32) {
        self.open = Some(match erase {
            true => Open::Erase(self.guides.clone()),
            false => Open::Draw(Guide {
                lines: vec![Vec::new()],
            }),
        });
        self.extend(input, reach);
    }

    /// Continue the stroke. Says whether there is one.
    pub fn extend(&mut self, input: BrushInput, reach: f32) -> bool {
        match &mut self.open {
            None => return false,
            Some(Open::Draw(guide)) => {
                let point = GuidePoint {
                    at: input.position,
                    normal: input.normal.normalize_or(Vec3::Y),
                };
                let lines = guide.lines.len();
                let line = guide.lines.last_mut().expect("begun with one");
                if line.len() == MAX_POINTS && lines < MAX_LINES {
                    let end = line[line.len() - 1];
                    guide.lines.push(vec![end, point]);
                } else if line.len() < MAX_POINTS {
                    line.push(point);
                }
                self.revision += 1;
            }
            Some(Open::Erase(_)) => {
                let count = self.guides.len();
                self.guides
                    .retain(|guide| guide.distance(input.position) > reach);
                self.revision += u64::from(self.guides.len() < count);
            }
        }
        true
    }

    /// The pointer left the object and came back: do not connect the two places.
    pub fn lift(&mut self) {
        if let Some(Open::Draw(guide)) = &mut self.open
            && guide.lines.len() < MAX_LINES
        {
            guide.lines.push(Vec::new());
        }
    }

    /// End the stroke. The line becomes a guide on the surface and, across the chosen
    /// axes, its mirror images as well.
    pub fn finish(&mut self, mesh: &ChunkedMesh, symmetry: [bool; 3]) {
        match self.open.take() {
            None => {}
            Some(Open::Erase(before)) => {
                if before.len() > self.guides.len() {
                    self.record(before);
                }
            }
            Some(Open::Draw(drawn)) => {
                self.revision += 1;
                let guide = drawn.finished(mesh, symmetry);
                if !guide.lines.is_empty() && self.guides.len() < MAX_GUIDES {
                    let mut guides = self.guides.clone();
                    guides.push(guide);
                    self.change(guides);
                }
            }
        }
    }

    pub fn cancel(&mut self) {
        if let Some(open) = self.open.take() {
            if let Open::Erase(before) = open {
                self.guides = before;
            }
            self.revision += 1;
        }
    }

    /// Give the entity its copy.
    pub fn store(&mut self, target: Entity, commands: &mut Commands) {
        if !std::mem::take(&mut self.unsaved) {
            return;
        }
        let mut target = commands.entity(target);
        match self.guides.is_empty() {
            true => target.try_remove::<SculptGuides>(),
            false => target.try_insert(SculptGuides(self.guides.clone())),
        };
    }

    /// Stop showing the guides.
    pub fn close(&mut self, commands: &mut Commands) {
        if let Some(shown) = self.shown.take() {
            commands.entity(shown.entity).try_despawn();
        }
    }

    /// The lines for a remesh whose edges turn along with them as far as `reach`.
    pub fn curves(&self, reach: f32) -> Vec<GuideCurve> {
        let lines = self.guides.iter().flat_map(|guide| &guide.lines);
        lines
            .map(|line| GuideCurve {
                points: line.iter().map(|point| point.at).collect(),
                radius: reach,
                strength: 1.0,
            })
            .collect()
    }

    /// The same with the line that is being drawn or without those being removed.
    pub fn live_curves(&self, reach: f32) -> Vec<GuideCurve> {
        let mut curves = self.curves(reach);
        if let Some(Open::Draw(guide)) = &self.open {
            let lines = guide.lines.iter().filter(|line| line.len() > 1);
            curves.extend(lines.map(|line| GuideCurve {
                points: line.iter().map(|point| point.at).collect(),
                radius: reach,
                strength: 1.0,
            }));
        }
        curves
    }

    /// Bring the guides back to a surface that was changed below them.
    fn settle(&mut self, mesh: &ChunkedMesh, geometry: u64) {
        self.lies_on = geometry;
        let size = size(mesh);
        let mut moved = false;
        for point in self.guides.iter_mut().flat_map(|g| &mut g.lines).flatten() {
            if let Some(found) = place(mesh, *point, size * 0.1)
                && found.at.distance(point.at) > size * 1e-4
            {
                *point = found;
                moved = true;
            }
        }
        if moved {
            self.touch();
        }
    }
}

/// Diagonal of the object.
fn size(mesh: &ChunkedMesh) -> f32 {
    mesh.bounds.min.distance(mesh.bounds.max)
}

/// The nearest place of the surface above or below a point.
fn place(mesh: &ChunkedMesh, point: GuidePoint, reach: f32) -> Option<GuidePoint> {
    // Begin a little off the surface, or a point on it could miss it.
    let back = reach * 0.02;
    [point.normal, -point.normal]
        .into_iter()
        .filter_map(|way| mesh.raycast(point.at - way * back, way))
        .map(|hit| GuidePoint {
            at: hit.position,
            normal: hit.normal,
        })
        .filter(|found| {
            found.at.distance(point.at) <= reach && found.normal.dot(point.normal) > 0.2
        })
        .min_by(|a, b| {
            let away = |found: &GuidePoint| found.at.distance_squared(point.at);
            away(a).total_cmp(&away(b))
        })
}

fn length(line: &[GuidePoint]) -> f32 {
    line.windows(2)
        .map(|ends| ends[0].at.distance(ends[1].at))
        .sum()
}

/// Distance of a place from a line.
fn distance(line: &[GuidePoint], at: Vec3) -> f32 {
    let parts = line.windows(2).map(|ends| {
        let way = ends[1].at - ends[0].at;
        let share = (at - ends[0].at).dot(way) / way.length_squared().max(f32::MIN_POSITIVE);
        at.distance(ends[0].at + way * share.clamp(0.0, 1.0))
    });
    parts.fold(f32::MAX, f32::min)
}

impl Guide {
    fn distance(&self, at: Vec3) -> f32 {
        let lines = self.lines.iter().map(|line| distance(line, at));
        lines.fold(f32::MAX, f32::min)
    }

    /// Smooth even lines on the surface with their mirror images.
    fn finished(self, mesh: &ChunkedMesh, symmetry: [bool; 3]) -> Self {
        let size = size(mesh);
        let mut lines: Vec<Vec<GuidePoint>> = Vec::new();
        let parts = self.lines.iter().flat_map(|line| without_jumps(line, size));
        for part in parts {
            let mut line = smooth(part, size);
            if length(&line) < size * 0.01 {
                continue;
            }
            // A line drawn along the mirror plane runs in it.
            let mut across = symmetry;
            for (axis, across) in across.iter_mut().enumerate() {
                if *across && line.iter().all(|p| p.at[axis].abs() < size * 0.012) {
                    line.iter_mut().for_each(|p| p.at[axis] = 0.0);
                    *across = false;
                }
            }
            line.par_iter_mut()
                .for_each(|p| *p = place(mesh, *p, size * 0.03).unwrap_or(*p));
            let images = (1..8u8).filter(|i| (0..3).all(|a| i >> a & 1 == 0 || across[a]));
            let images: Vec<_> = images.filter_map(|i| mirrored(mesh, &line, i)).collect();
            for line in std::iter::once(line).chain(images) {
                let known = |known: &Vec<GuidePoint>| {
                    line.iter().all(|p| distance(known, p.at) < size * 0.005)
                };
                if !lines.iter().any(known) && lines.len() < MAX_LINES {
                    lines.push(line);
                }
            }
        }
        Self { lines }
    }
}

/// The image of a line on the other side, if the surface is there as well.
fn mirrored(mesh: &ChunkedMesh, line: &[GuidePoint], image: u8) -> Option<Vec<GuidePoint>> {
    let sign = |axis: u8| if image >> axis & 1 == 1 { -1.0 } else { 1.0 };
    let signs = Vec3::new(sign(0), sign(1), sign(2));
    let reach = size(mesh) * 0.05;
    let image: Vec<_> = line
        .par_iter()
        .filter_map(|point| {
            let point = GuidePoint {
                at: point.at * signs,
                normal: point.normal * signs,
            };
            place(mesh, point, reach)
        })
        .collect();
    (image.len() * 10 >= line.len() * 9 && image.len() > 1).then_some(image)
}

/// Parts of a line between jumps, where the pointer went over an edge of the view to
/// a surface behind it.
fn without_jumps(line: &[GuidePoint], size: f32) -> impl Iterator<Item = &[GuidePoint]> {
    let mut steps: Vec<f32> = line
        .windows(2)
        .map(|ends| ends[0].at.distance(ends[1].at))
        .collect();
    steps.sort_unstable_by(f32::total_cmp);
    let usual = steps.get(steps.len() / 2).copied().unwrap_or(0.0);
    let longest = (usual * 8.0).max(size * 0.04);
    line.chunk_by(move |a, b| a.at.distance(b.at) <= longest)
}

/// The line with even steps and without the tremble of the hand.
fn smooth(line: &[GuidePoint], size: f32) -> Vec<GuidePoint> {
    let whole = length(line);
    if line.len() < 2 || whole <= 0.0 {
        return Vec::new();
    }
    let closed = whole > size * 0.1 && line[0].at.distance(line[line.len() - 1].at) < whole * 0.04;
    let mut line = line.to_vec();
    if closed {
        line.push(line[0]);
    }
    let whole = length(&line);
    let step = (size * 0.004).max(whole / FINE_POINTS);
    let count = (whole / step).ceil().max(2.0) as usize;
    let mut even = Vec::with_capacity(count + 1);
    let (mut part, mut before) = (0, 0.0);
    for i in 0..=count {
        let wanted = whole * i as f32 / count as f32;
        let own = |part: usize| line[part].at.distance(line[part + 1].at);
        while part + 2 < line.len() && before + own(part) < wanted {
            before += own(part);
            part += 1;
        }
        let share = ((wanted - before) / own(part).max(f32::MIN_POSITIVE)).clamp(0.0, 1.0);
        let (a, b) = (line[part], line[part + 1]);
        even.push(GuidePoint {
            at: a.at.lerp(b.at, share),
            normal: a.normal.lerp(b.normal, share).normalize_or(a.normal),
        });
    }
    let last = even.len() - 1;
    for _ in 0..8 {
        let old = even.clone();
        for i in 0..=last {
            let (a, b) = match i {
                0 if closed => (last - 1, 1),
                i if i == last && closed => (last - 1, 1),
                i if i == 0 || i == last => continue,
                i => (i - 1, i + 1),
            };
            even[i].at = old[i].at * 0.5 + (old[a].at + old[b].at) * 0.25;
        }
    }
    even
}

/// Keep the guides on the surface, on their object and on screen.
pub(super) fn show_guides(
    state: Res<SculptState>,
    mut data: ResMut<SculptingData>,
    gizmos: Option<ResMut<Assets<GizmoAsset>>>,
    mut commands: Commands,
) {
    let Some(target) = state.target_entity.filter(|_| state.active) else {
        return;
    };
    let geometry = data.geometry_revision;
    let resting = state.current_stroke_id.is_none();
    let displacement = data.displacement.clone();
    let as_deep = |shown: &Shown| {
        shown.displacement.as_ref().map(Arc::as_ptr) == displacement.as_ref().map(Arc::as_ptr)
    };
    let needed = |guides: &GuideSession| {
        let shown = guides.shown.as_ref().map(|shown| shown.revision);
        guides.unsaved
            || guides.shown.as_ref().is_some_and(|shown| !as_deep(shown))
            || guides.lies_on != geometry
            || shown != Some(guides.revision) && (shown.is_some() || !guides.is_blank())
    };
    if !needed(&data.guides) {
        return;
    }
    let data = &mut *data;
    if let Some(mesh) = &data.chunked_mesh
        && data.guides.lies_on != geometry
        && resting
    {
        data.guides.settle(mesh, geometry);
    }
    if resting {
        data.guides.store(target, &mut commands);
    }
    let guides = &mut data.guides;
    let current = guides.shown.as_ref();
    let current = current.is_some_and(|s| s.revision == guides.revision && as_deep(s));
    let Some(mut gizmos) = gizmos.filter(|_| !current) else {
        return;
    };
    guides.close(&mut commands);
    if guides.is_blank() {
        return;
    }
    let picture = guides.picture(data.chunked_mesh.as_ref(), data.displacement.as_deref());
    let entity = commands.spawn((
        ChildOf(target),
        Gizmo {
            handle: gizmos.add(picture),
            line_config: GizmoLineConfig {
                width: if guides.drawing { 5.0 } else { 2.5 },
                ..default()
            },
            // Just before the surface, so the other side stays hidden.
            depth_bias: -0.001,
        },
    ));
    guides.shown = Some(Shown {
        revision: guides.revision,
        displacement,
        entity: entity.id(),
    });
}

impl GuideSession {
    /// Whether there is nothing to show.
    fn is_blank(&self) -> bool {
        self.guides.is_empty() && !matches!(self.open, Some(Open::Draw(_)))
    }

    /// The lines a little above the surface, as it is shown.
    fn picture(
        &self,
        mesh: Option<&ChunkedMesh>,
        displacement: Option<&Displacement>,
    ) -> GizmoAsset {
        let size = mesh.map_or(1.0, size);
        let seen = |point: &GuidePoint| {
            let (Some(mesh), Some(displacement)) = (mesh, displacement) else {
                return point.at;
            };
            let from = point.at + point.normal * size * 0.001;
            let hit = mesh.raycast(from, -point.normal);
            hit.map_or(point.at, |hit| mesh.seen(&hit, displacement))
        };
        const GUIDE: Color = Color::srgb(1.0, 0.62, 0.1);
        const OPEN: Color = Color::srgb(1.0, 0.85, 0.3);
        let mut picture = GizmoAsset::default();
        let open = match &self.open {
            Some(Open::Draw(guide)) => Some((guide, OPEN)),
            _ => None,
        };
        let guides = self.guides.iter().map(|guide| (guide, GUIDE));
        for (guide, color) in guides.chain(open) {
            for line in guide.lines.iter().filter(|line| line.len() > 1) {
                let above = line.iter().map(|p| seen(p) + p.normal * size * 0.0015);
                picture.linestrip(above, color);
            }
        }
        picture
    }
}
