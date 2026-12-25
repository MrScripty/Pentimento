//! Cutting along lines drawn on the view.

use crate::poly_mesh::links::{Links, Topology};
use crate::poly_mesh::pieces::{Pieces, inside};
use crate::poly_mesh::{Patched, Picked, PolyMesh, Refusal};
use glam::Vec3;
use std::sync::Arc;

/// Where the user looks from, in the space of the mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sight {
    /// From a point.
    From(Vec3),
    /// Everywhere in the same direction.
    Along(Vec3),
}

impl Sight {
    pub fn toward(&self, point: Vec3) -> Vec3 {
        match self {
            Self::From(eye) => point - eye,
            Self::Along(direction) => *direction,
        }
    }
    /// Positive if `c` appears to the left of the way from `a` to `b`, or always the
    /// other way round.
    fn side(&self, a: Vec3, b: Vec3, c: Vec3) -> f32 {
        (b - a).cross(c - a).dot(self.toward(a))
    }
}

/// An element at which a cut has a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spot {
    Vertex(u32),
    /// A share of the way from the end with the lower number.
    Edge {
        edge: u32,
        at: f32,
    },
    Face(u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KnifePoint {
    pub spot: Spot,
    pub place: Vec3,
}

/// A cut in progress. Finished parts are already cut into its own mesh, so later
/// points can lie on them; the object changes only when the user applies the cut.
#[derive(Clone)]
pub struct Knife {
    now: State,
    earlier: Vec<State>,
}

#[derive(Clone)]
struct State {
    mesh: PolyMesh,
    links: Arc<Links>,
    /// Edges made so far.
    cuts: Vec<[u32; 2]>,
    last: Option<KnifePoint>,
    /// The last point on the outline of a face, and the points inside this face since.
    root: Option<KnifePoint>,
    inner: Vec<Vec3>,
}

/// A point of a straight cut and the face crossed on the way there.
struct Step {
    face: u32,
    point: KnifePoint,
}

const LOST: Refusal = Refusal::new(
    "The cut has to run over connected faces that you can see. Click a point closer to the last one.",
);

impl Knife {
    pub fn new(mesh: &PolyMesh, links: &Arc<Links>) -> Self {
        Self {
            now: State {
                mesh: mesh.clone(),
                links: links.clone(),
                cuts: Vec::new(),
                last: None,
                root: None,
                inner: Vec::new(),
            },
            earlier: Vec::new(),
        }
    }
    /// The mesh with all finished cuts. Points refer to its elements.
    pub fn topology(&self) -> Topology<'_> {
        Topology::new(&self.now.mesh, &self.now.links)
    }
    pub fn point_count(&self) -> usize {
        self.earlier.len()
    }
    pub fn last(&self) -> Option<&KnifePoint> {
        self.now.last.as_ref()
    }
    /// The cut so far, for showing it.
    pub fn lines(&self) -> Vec<[Vec3; 2]> {
        let now = &self.now;
        let cuts = now.cuts.iter().map(|e| e.map(|v| now.mesh.position(v)));
        let open: Vec<Vec3> = now
            .root
            .map(|p| p.place)
            .into_iter()
            .chain(now.inner.iter().copied())
            .collect();
        cuts.chain(open.windows(2).map(|w| [w[0], w[1]])).collect()
    }
    /// The way a straight cut would take to another point.
    pub fn way_to(&self, to: &KnifePoint, sight: Sight) -> Result<Vec<Vec3>, Refusal> {
        let Some(from) = &self.now.last else {
            return Ok(vec![to.place]);
        };
        let steps = trace(self.topology(), from, to, sight)?;
        let places = steps.iter().map(|step| step.point.place);
        Ok(std::iter::once(from.place).chain(places).collect())
    }
    /// Take back the last point.
    pub fn undo(&mut self) -> bool {
        let Some(state) = self.earlier.pop() else {
            return false;
        };
        self.now = state;
        true
    }
    /// Cut straight on to another point.
    pub fn add(&mut self, to: KnifePoint, sight: Sight) -> Result<(), Refusal> {
        let next = self.now.with(to, sight)?;
        self.earlier.push(std::mem::replace(&mut self.now, next));
        Ok(())
    }
    /// The cut mesh and its new edges. Ends that do not reach an edge are left out.
    pub fn finish(&self) -> Result<(PolyMesh, Arc<Links>, Picked), Refusal> {
        let now = &self.now;
        if now.cuts.is_empty() {
            return Err(Refusal::new(
                "A cut has to go from one edge of a face to another. Click further points first.",
            ));
        }
        Ok((
            now.mesh.clone(),
            now.links.clone(),
            Picked::Edges(now.cuts.clone()),
        ))
    }
}

impl State {
    fn with(&self, to: KnifePoint, sight: Sight) -> Result<Self, Refusal> {
        let mut next = self.clone();
        next.last = Some(to);
        let Some(from) = &self.last else {
            match to.spot {
                Spot::Face(_) => next.inner = vec![to.place],
                _ => next.root = Some(to),
            }
            return Ok(next);
        };
        let topology = Topology::new(&self.mesh, &self.links);
        let steps = trace(topology, from, &to, sight)?;
        self.check_crossing(from.place, steps[0].point.place, sight)?;
        let mut pieces = Pieces::new(topology);
        let vertex = |pieces: &mut Pieces, point: &KnifePoint| match point.spot {
            Spot::Vertex(vertex) => Some(vertex),
            Spot::Edge { edge, at } => Some(pieces.split_edge(edge, at)),
            Spot::Face(_) => None,
        };
        let mut root = match &self.root {
            Some(point) if steps.iter().any(|s| !matches!(s.point.spot, Spot::Face(_))) => {
                vertex(&mut pieces, point)
            }
            _ => None,
        };
        let mut cut = false;
        for step in &steps {
            let Some(end) = vertex(&mut pieces, &step.point) else {
                next.inner.push(step.point.place);
                continue;
            };
            let inner = std::mem::take(&mut next.inner);
            if let Some(start) = root {
                if start == end && !inner.is_empty() {
                    return Err(Refusal::new(
                        "A cut cannot return to the same corner inside one face.",
                    ));
                }
                let chain: Vec<u32> = inner.iter().map(|p| pieces.add_vertex(*p)).collect();
                if pieces.split_face(step.face, start, end, &chain) {
                    let mut all = vec![start];
                    all.extend(chain);
                    all.push(end);
                    next.cuts.extend(all.windows(2).map(|w| [w[0], w[1]]));
                } else if !chain.is_empty() {
                    return Err(LOST);
                }
            }
            root = Some(end);
            cut = true;
        }
        if !cut {
            return Ok(next);
        }
        let done = Patched::new(&self.mesh, &self.links, pieces.finish(Picked::default()))?;
        let place = |v: u32| done.vertex(v).ok_or(LOST);
        for cut in &mut next.cuts {
            *cut = [place(cut[0])?, place(cut[1])?];
        }
        let vertex = place(root.expect("a cut ends at the outline"))?;
        let point = KnifePoint {
            spot: Spot::Vertex(vertex),
            place: done.mesh.position(vertex),
        };
        next.root = Some(point);
        next.last = Some(if matches!(to.spot, Spot::Face(_)) {
            // The face may be in pieces now; find the one with the point.
            let topology = done.topology();
            let depth = |corner: &u32| {
                let points: Vec<Vec3> = topology.mesh.points(topology.face_of(*corner)).collect();
                inside(&points, to.place)
            };
            let corners = topology.vertex_corners(vertex).iter();
            let best = corners.max_by(|a, b| depth(a).total_cmp(&depth(b)));
            KnifePoint {
                spot: Spot::Face(topology.face_of(*best.ok_or(LOST)?)),
                ..to
            }
        } else {
            point
        });
        next.mesh = done.mesh;
        next.links = done.links;
        Ok(next)
    }

    /// Refuse a line across the part of the cut that is still inside its face.
    fn check_crossing(&self, from: Vec3, to: Vec3, sight: Sight) -> Result<(), Refusal> {
        let open: Vec<Vec3> = self
            .root
            .map(|p| p.place)
            .into_iter()
            .chain(self.inner.iter().copied())
            .collect();
        // The last line shares its end with the new one.
        let earlier = open.len().saturating_sub(1);
        let crosses = open[..earlier].windows(2).any(|w| {
            sight.side(from, to, w[0]) * sight.side(from, to, w[1]) < 0.0
                && sight.side(w[0], w[1], from) * sight.side(w[0], w[1], to) < 0.0
        });
        if crosses {
            return Err(Refusal::new("A cut cannot cross itself inside one face."));
        }
        Ok(())
    }
}

/// The plane of the eye and a line on the view, with a measure along the line.
struct Slice {
    sight: Sight,
    origin: Vec3,
    normal: Vec3,
    ahead: Vec3,
    along: Vec3,
}

impl Slice {
    fn new(sight: Sight, from: Vec3, to: Vec3) -> Option<Self> {
        let ahead = sight.toward(from).try_normalize()?;
        let normal = ahead.cross(to - from).try_normalize()?;
        Some(Self {
            sight,
            origin: from,
            normal,
            ahead,
            along: normal.cross(ahead),
        })
    }
    fn distance(&self, point: Vec3) -> f32 {
        (point - self.origin).dot(self.normal)
    }
    /// Grows from the start of the line to its end, as seen on the view.
    fn progress(&self, point: Vec3) -> f32 {
        match self.sight {
            Sight::From(eye) => {
                let to = point - eye;
                to.dot(self.along).atan2(to.dot(self.ahead))
            }
            Sight::Along(_) => (point - self.origin).dot(self.along),
        }
    }
}

/// Points where the slice crosses the outline of a face.
fn crossings(
    topology: Topology,
    face: u32,
    slice: &Slice,
    known: [&KnifePoint; 2],
) -> Vec<KnifePoint> {
    let range = topology.mesh.face_range(face);
    let points: Vec<Vec3> = topology.mesh.points(face).collect();
    let size = points
        .iter()
        .map(|p| p.distance(points[0]))
        .fold(0.0, f32::max);
    let distance = |i: usize| {
        let vertex = topology.vertex(range.start + i as u32);
        if known.iter().any(|k| k.spot == Spot::Vertex(vertex)) {
            return 0.0;
        }
        let distance = slice.distance(points[i]);
        if distance.abs() < size * 1.0e-5 {
            0.0
        } else {
            distance
        }
    };
    let distances: Vec<f32> = (0..points.len()).map(distance).collect();
    let mut found = Vec::new();
    for (i, corner) in range.enumerate() {
        let j = (i + 1) % points.len();
        let (a, b) = (distances[i], distances[j]);
        if a == 0.0 {
            found.push(KnifePoint {
                spot: Spot::Vertex(topology.vertex(corner)),
                place: points[i],
            });
        } else if a * b < 0.0 {
            let edge = topology.edge_of(corner);
            let on = |k: &&&KnifePoint| matches!(k.spot, Spot::Edge { edge: e, .. } if e == edge);
            if let Some(known) = known.iter().find(on) {
                found.push(**known);
                continue;
            }
            let [low, high] = topology.ends(edge);
            let (low, high) = (topology.mesh.position(low), topology.mesh.position(high));
            let (from, to) = (slice.distance(low), slice.distance(high));
            let at = from / (from - to);
            found.push(KnifePoint {
                spot: Spot::Edge { edge, at },
                place: low.lerp(high, at),
            });
        }
    }
    found
}

fn faces_of(topology: Topology, spot: Spot) -> Vec<u32> {
    match spot {
        Spot::Vertex(vertex) => super::faces_at(topology, [vertex]),
        Spot::Edge { edge, .. } => topology.edge_faces(edge).collect(),
        Spot::Face(face) => vec![face],
    }
}

/// Follow a straight line on the view from one point to another across the faces.
fn trace(
    topology: Topology,
    from: &KnifePoint,
    to: &KnifePoint,
    sight: Sight,
) -> Result<Vec<Step>, Refusal> {
    let slice = Slice::new(sight, from.place, to.place)
        .ok_or(Refusal::new("This point is too close to the last one."))?;
    let end = slice.progress(to.place);
    let tiny = end * 1.0e-5;
    let goal = faces_of(topology, to.spot);
    let mut at = *from;
    let mut steps: Vec<Step> = Vec::new();
    let mut front = None;
    for _ in 0..=topology.edge_slots() {
        let done = slice.progress(at.place);
        let mut best: Option<(bool, f32, Step)> = None;
        for face in faces_of(topology, at.spot) {
            let mut ahead: Vec<(f32, KnifePoint)> = crossings(topology, face, &slice, [&at, to])
                .into_iter()
                .filter(|p| p.spot != at.spot && p.spot != to.spot)
                .map(|p| (slice.progress(p.place), p))
                .filter(|(s, _)| *s > done + tiny && *s < end - tiny)
                .collect();
            ahead.sort_by(|a, b| a.0.total_cmp(&b.0));
            if goal.contains(&face) && ahead.is_empty() {
                steps.push(Step { face, point: *to });
                return Ok(steps);
            }
            let Some(&(progress, point)) = ahead.first() else {
                continue;
            };
            let outline: Vec<Vec3> = topology.mesh.points(face).collect();
            let size = outline[0].distance(outline[1]) as f64;
            // The way may lead over a gap in a face that is bent inwards.
            if inside(&outline, at.place.midpoint(point.place)) < -size * 1.0e-3 {
                continue;
            }
            let shown = topology.mesh.area_normal(face).dot(sight.toward(at.place)) < 0.0;
            if front.is_some_and(|front| front != shown) {
                continue;
            }
            let better = best
                .as_ref()
                .is_none_or(|(other, s, _)| (shown, -progress) > (*other, -*s));
            if better {
                best = Some((shown, progress, Step { face, point }));
            }
        }
        let (shown, _, step) = best.ok_or(LOST)?;
        front = Some(shown);
        at = step.point;
        steps.push(step);
    }
    Err(LOST)
}
