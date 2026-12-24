//! Changing the numbers of a running operation with the pointer or by typing them.

use super::session::{Order, Session, center, direction};
use super::view::Sighting;
use bevy::prelude::*;
use pentimento_ipc::{CoordinateSpace, ExtrudeAlong, GizmoAxis, ModelOperation};

/// An operation that follows the pointer until the user applies it.
pub(super) struct Drag {
    pub order: Order,
    /// Point in the scene around which it happens.
    pub pivot: Vec3,
    /// Direction of extruded faces.
    along: Vec3,
    start: Vec2,
    /// Last place of the pointer, and the turns it made around the pivot.
    pointer: Vec2,
    turned: f32,
    pub axis: GizmoAxis,
    pub space: CoordinateSpace,
    /// Number typed so far.
    pub typed: String,
    /// The operation ends when the button is released.
    pub held: bool,
    rotation: Quat,
    /// The edge that a loop slides along, on the view.
    rail: Option<[Vec2; 2]>,
}

/// Steps in which numbers change while Ctrl is held.
const LENGTH_STEP: f32 = 0.1;
const ANGLE_STEP: f32 = 5.0;
/// Pixels from the middle within which any movement makes an inset wider.
const NEAR_CENTER: f32 = 40.0;

fn snapped(value: f32, step: f32, snap: bool) -> f32 {
    if snap {
        (value / step).round() * step
    } else {
        value
    }
}

impl Drag {
    pub fn new(session: &Session, operation: ModelOperation, start: Vec2) -> Option<Self> {
        Some(Self {
            order: Order { operation, edge: 0 },
            pivot: center(session.now(), &session.space)?,
            along: direction(session.now(), &session.space).unwrap_or(Vec3::Y),
            start,
            pointer: start,
            turned: 0.0,
            axis: GizmoAxis::None,
            space: CoordinateSpace::Global,
            typed: String::new(),
            held: false,
            rotation: session.space.rotation,
            rail: None,
        })
    }

    /// Slide new loops along the edge they start from.
    pub fn slide(session: &Session, edge: u32, cuts: u32, start: Vec2, view: &Sighting) -> Self {
        let topology = session.now().topology();
        let points = topology
            .edge_points(edge)
            .map(|p| session.space.world.transform_point3(p));
        let rail = points.map(|p| view.project(p));
        Self {
            order: Order {
                operation: ModelOperation::LoopCut { cuts, slide: 0.0 },
                edge,
            },
            pivot: points[0].midpoint(points[1]),
            along: Vec3::Y,
            start,
            pointer: start,
            turned: 0.0,
            axis: GizmoAxis::None,
            space: CoordinateSpace::Global,
            typed: String::new(),
            held: false,
            rotation: session.space.rotation,
            rail: rail[0].zip(rail[1]).map(|(a, b)| [a, b]),
        }
    }

    /// Place of the pointer when the drag began.
    pub fn start(&self) -> Vec2 {
        self.start
    }

    /// Where the pointer was last.
    pub fn pointer(&self) -> Vec2 {
        self.pointer
    }

    pub fn takes_axes(&self) -> bool {
        matches!(
            self.order.operation,
            ModelOperation::Move { .. }
                | ModelOperation::ExtrudeEdges { .. }
                | ModelOperation::Rotate { .. }
                | ModelOperation::Scale { .. }
        )
    }

    fn basis(&self) -> [Vec3; 3] {
        let turn = match self.space {
            CoordinateSpace::Global => Quat::IDENTITY,
            CoordinateSpace::Local => self.rotation,
        };
        [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| turn * axis)
    }

    /// The axis a movement is held to, or the one a plane leaves out.
    fn locked(&self) -> Option<(usize, bool)> {
        Some(match self.axis {
            GizmoAxis::None => return None,
            GizmoAxis::X => (0, false),
            GizmoAxis::Y => (1, false),
            GizmoAxis::Z => (2, false),
            GizmoAxis::YZ => (0, true),
            GizmoAxis::XZ => (1, true),
            GizmoAxis::XY => (2, true),
        })
    }

    /// Whether applying it would only add faces without any width.
    pub fn does_nothing(&self) -> bool {
        match self.order.operation {
            ModelOperation::Inset { width, depth, .. } => width == 0.0 && depth == 0.0,
            ModelOperation::Bevel { width, .. } => width == 0.0,
            _ => false,
        }
    }

    pub fn typed_number(&self) -> Option<f32> {
        self.typed.parse().ok()
    }

    /// Take a character of a number. Returns whether it was one.
    pub fn type_character(&mut self, character: char) -> bool {
        match character {
            '0'..='9' if self.typed.len() < 12 => self.typed.push(character),
            '.' if !self.typed.contains('.') => self.typed.push('.'),
            // The sign may come at any time.
            '-' => {
                self.typed = match self.typed.strip_prefix('-') {
                    Some(rest) => rest.into(),
                    None => format!("-{}", self.typed),
                }
            }
            '0'..='9' | '.' => {}
            _ => return false,
        }
        true
    }

    /// Follow the pointer, or show the typed number.
    pub fn update(&mut self, pointer: Vec2, view: &Sighting, snap: bool) {
        if let Some(center) = view.project(self.pivot) {
            let (a, b) = (self.pointer - center, pointer - center);
            if a.length() > 2.0 && b.length() > 2.0 {
                self.turned += a.angle_to(b);
            }
        }
        self.pointer = pointer;
        let typed = self.typed_number();
        let basis = self.basis();
        let locked = self.locked();
        let pixel = view.pixel_size(self.pivot);
        let distances = view.project(self.pivot).map(|center| {
            let from = self.start.distance(center);
            (from, pointer.distance(center))
        });
        let far = self.start.distance(pointer) * pixel;
        let offset = self.offset(view, snap);
        match &mut self.order.operation {
            ModelOperation::Move { offset: value, .. }
            | ModelOperation::ExtrudeEdges { offset: value } => {
                *value = match typed {
                    // Without an axis a number means the first one, as usual.
                    Some(typed) => (basis[locked.map_or(0, |(axis, _)| axis)] * typed).to_array(),
                    None => offset.to_array(),
                };
            }
            ModelOperation::Rotate { axis, angle, .. } => {
                // Around the view, unless an axis is given.
                let around = match locked {
                    Some((i, _)) => basis[i],
                    None => -view.forward,
                };
                let toward = if around.dot(view.forward) > 0.0 {
                    -1.0
                } else {
                    1.0
                };
                *axis = around.to_array();
                // Pixels count downwards, so their angles run the other way.
                *angle = typed.unwrap_or_else(|| {
                    snapped(-self.turned.to_degrees() * toward, ANGLE_STEP, snap)
                });
            }
            ModelOperation::Scale { factors, local, .. } => {
                let factor = typed.unwrap_or_else(|| {
                    let ratio = distances.map_or(1.0, |(from, to)| to / from.max(8.0));
                    snapped(ratio, LENGTH_STEP, snap)
                });
                let mut all = [factor; 3];
                if let Some((axis, plane)) = locked {
                    for (i, value) in all.iter_mut().enumerate() {
                        if (i == axis) == plane {
                            *value = 1.0;
                        }
                    }
                }
                *factors = all;
                *local = self.space == CoordinateSpace::Local;
            }
            ModelOperation::Extrude { distance, along } => {
                *distance = typed.unwrap_or_else(|| {
                    let line = |pixel| view.along_line(pixel, self.pivot, self.along);
                    let moved = match (line(self.start), line(pointer)) {
                        (Some(from), Some(to)) if *along != ExtrudeAlong::Each => to - from,
                        // Pointing at the camera, up means out.
                        _ => (self.start.y - pointer.y) * pixel,
                    };
                    snapped(moved, LENGTH_STEP, snap)
                });
            }
            ModelOperation::Inset { width, .. } => {
                *width = typed.unwrap_or_else(|| {
                    let inwards = match distances {
                        Some((from, to)) if from > NEAR_CENTER => (from - to) * pixel,
                        // From the middle every way leads outwards.
                        _ => far,
                    };
                    snapped(inwards.max(0.0), LENGTH_STEP / 2.0, snap)
                });
            }
            ModelOperation::Bevel { width, .. } => {
                *width = typed
                    .unwrap_or_else(|| snapped(far, LENGTH_STEP / 2.0, snap))
                    .abs();
            }
            ModelOperation::LoopCut { cuts, slide } => {
                *slide = typed.unwrap_or_else(|| {
                    let Some([a, b]) = self.rail else {
                        return 0.0;
                    };
                    let along = b - a;
                    let share = (pointer - self.start).dot(along) / along.length_squared().max(1.0);
                    snapped(share * (*cuts + 1) as f32, LENGTH_STEP, snap)
                });
                *slide = slide.clamp(-0.999, 0.999);
            }
            ModelOperation::Subdivide { .. }
            | ModelOperation::MergeByDistance { .. }
            | ModelOperation::Bridge { .. } => {}
        }
    }

    /// Movement in the scene from the start of the drag to the pointer.
    fn offset(&self, view: &Sighting, snap: bool) -> Vec3 {
        let basis = self.basis();
        let pixel = view.pixel_size(self.pivot);
        let across = self.pointer - self.start;
        // For planes and lines that are seen from their end.
        let flat = (view.right * across.x - view.up * across.y) * pixel;
        let in_plane = |normal: Vec3| {
            let from = view.on_plane(self.start, self.pivot, normal);
            from.zip(view.on_plane(self.pointer, self.pivot, normal))
                .map(|(from, to)| to - from)
        };
        let offset = match self.locked() {
            None => in_plane(view.forward).unwrap_or(flat),
            Some((axis, true)) => {
                let normal = basis[axis];
                in_plane(normal).unwrap_or(flat - normal * flat.dot(normal))
            }
            Some((axis, false)) => {
                let line = |pixel| view.along_line(pixel, self.pivot, basis[axis]);
                let moved = line(self.start).zip(line(self.pointer));
                basis[axis] * moved.map_or(flat.dot(basis[axis]), |(from, to)| to - from)
            }
        };
        if !snap {
            return offset;
        }
        // Snap along the axes in use, so a lock stays exact.
        let parts = basis.map(|axis| axis * snapped(offset.dot(axis), LENGTH_STEP, true));
        parts.into_iter().sum()
    }

    /// Change the whole number of an operation that has one, such as the segments.
    pub fn count(&mut self, by: i32) {
        let change = |value: &mut u32, most: u32| {
            *value = value.saturating_add_signed(by).clamp(1, most);
        };
        match &mut self.order.operation {
            ModelOperation::Bevel { segments, .. } => change(segments, 64),
            ModelOperation::LoopCut { cuts, .. } => change(cuts, 1000),
            ModelOperation::Move { soft, .. }
            | ModelOperation::Rotate { soft, .. }
            | ModelOperation::Scale { soft, .. }
                if *soft > 0.0 =>
            {
                *soft = (*soft * 1.15f32.powi(by)).clamp(1.0e-4, 1.0e4);
            }
            _ => {}
        }
    }

    /// What happens now, for the user.
    pub fn describe(&self) -> String {
        let number = |value: f32| format!("{}", (value * 1000.0).round() / 1000.0);
        let axis = match self.locked() {
            None => String::new(),
            Some((axis, plane)) => format!(
                " {} {}{}",
                if plane { "without" } else { "along" },
                ["X", "Y", "Z"][axis],
                if self.space == CoordinateSpace::Local {
                    " of the object"
                } else {
                    ""
                }
            ),
        };
        let what = match self.order.operation {
            ModelOperation::Move { offset, .. } => {
                format!("Move {}{axis}", offset.map(number).join(", "))
            }
            ModelOperation::ExtrudeEdges { offset } => {
                format!("Extrude edges {}{axis}", offset.map(number).join(", "))
            }
            ModelOperation::Rotate { angle, .. } => {
                format!("Rotate {} degrees{axis}", number(angle))
            }
            ModelOperation::Scale { factors, .. } => {
                let shown = match self.locked() {
                    Some((axis, false)) => factors[axis],
                    Some((axis, true)) => factors[(axis + 1) % 3],
                    None => factors[0],
                };
                format!("Scale {}{axis}", number(shown))
            }
            ModelOperation::Extrude { distance, .. } => format!("Extrude {}", number(distance)),
            ModelOperation::Inset { width, .. } => format!("Inset {}", number(width)),
            ModelOperation::Bevel { width, segments } => {
                format!("Bevel {}, {segments} segments", number(width))
            }
            ModelOperation::LoopCut { cuts, slide } => {
                format!("Loop cut, {cuts} cuts, slide {}", number(slide))
            }
            _ => return String::new(),
        };
        let keys = match self.order.operation {
            ModelOperation::Bevel { .. } | ModelOperation::LoopCut { .. } => {
                "Scroll for more, type a number, click to apply, Esc to cancel"
            }
            _ if self.takes_axes() => {
                "X, Y or Z for an axis, type a number, click to apply, Esc to cancel"
            }
            _ => "Type a number, click to apply, Esc to cancel",
        };
        format!("{what}. {keys}.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh_edit::session::Space;
    use painting::poly_mesh::{Element, PolyMesh, Selection};

    fn square() -> Session {
        let points = vec![Vec3::ZERO, Vec3::X, Vec3::new(1., 0., -1.), Vec3::NEG_Z];
        let mesh = PolyMesh::from_polygons(points, [&[0u32, 1, 2, 3][..]], false).unwrap();
        let space = Space::new(&GlobalTransform::from_translation(Vec3::new(-0.5, 0., 0.5)));
        let mut session = Session::new(Entity::PLACEHOLDER, space, mesh, Element::Face);
        let all = Selection::all(session.now().topology(), Element::Face);
        session.select(all);
        session
    }

    fn view() -> Sighting {
        Sighting::looking(Vec3::new(0., 3., 4.), Vec3::ZERO, Vec2::new(800., 600.))
    }

    fn drag(operation: ModelOperation, from: Vec3) -> (Drag, Sighting) {
        let view = view();
        let start = view.project(from).unwrap();
        (Drag::new(&square(), operation, start).unwrap(), view)
    }

    const MOVE: ModelOperation = ModelOperation::Move {
        offset: [0.; 3],
        soft: 0.,
    };

    fn offset(drag: &Drag) -> Vec3 {
        match drag.order.operation {
            ModelOperation::Move { offset, .. } => offset.into(),
            _ => panic!(),
        }
    }

    #[test]
    fn what_is_dragged_stays_under_the_pointer() {
        let (mut drag, view) = drag(MOVE, Vec3::ZERO);
        drag.axis = GizmoAxis::X;
        drag.update(view.project(Vec3::X * 0.7).unwrap(), &view, false);
        assert!(
            offset(&drag).distance(Vec3::X * 0.7) < 1e-4,
            "{}",
            offset(&drag)
        );
        drag.axis = GizmoAxis::XZ;
        let to = Vec3::new(0.3, 0., -0.8);
        drag.update(view.project(to).unwrap(), &view, false);
        assert!(offset(&drag).distance(to) < 1e-3);
        drag.axis = GizmoAxis::None;
        drag.update(view.project(view.right * 0.5).unwrap(), &view, false);
        assert!(offset(&drag).distance(view.right * 0.5) < 1e-3);
        drag.axis = GizmoAxis::Y;
        drag.update(view.project(Vec3::Y * 0.27).unwrap(), &view, true);
        assert!(offset(&drag).distance(Vec3::Y * 0.3) < 1e-4);
    }

    #[test]
    fn typed_numbers_are_exact() {
        let (mut drag, view) = drag(MOVE, Vec3::ZERO);
        drag.axis = GizmoAxis::Z;
        for character in "1.25-".chars() {
            assert!(drag.type_character(character));
        }
        assert!(!drag.type_character('x'));
        drag.update(Vec2::new(3., 4.), &view, false);
        assert_eq!(offset(&drag), Vec3::Z * -1.25);
    }

    #[test]
    fn turning_follows_the_pointer_from_both_sides() {
        let turn = ModelOperation::Rotate {
            axis: [0., 1., 0.],
            angle: 0.,
            soft: 0.,
        };
        let above = Sighting::looking(Vec3::new(0., 5., 0.001), Vec3::ZERO, Vec2::splat(600.));
        let start = above.project(Vec3::X).unwrap();
        let mut drag = Drag::new(&square(), turn, start).unwrap();
        drag.axis = GizmoAxis::Y;
        // From X to -Z is a quarter turn around Y.
        for i in 1..=9 {
            let to = Quat::from_rotation_y((i as f32 * 10.0).to_radians()) * Vec3::X;
            drag.update(above.project(to).unwrap(), &above, false);
        }
        let ModelOperation::Rotate { angle, axis, .. } = drag.order.operation else {
            panic!()
        };
        assert!((angle - 90.0).abs() < 0.5, "{angle}");
        assert_eq!(axis, [0., 1., 0.]);
    }

    #[test]
    fn insets_widen_towards_the_middle_and_from_it() {
        let inset = ModelOperation::Inset {
            width: 0.,
            depth: 0.,
            each: false,
        };
        let width = |from: Vec3, to: Vec3| {
            let (mut drag, view) = drag(inset, from);
            drag.update(view.project(to).unwrap(), &view, false);
            match drag.order.operation {
                ModelOperation::Inset { width, .. } => width,
                _ => panic!(),
            }
        };
        assert!(width(Vec3::X, Vec3::X * 0.8) > 0.15);
        assert_eq!(width(Vec3::X, Vec3::X * 1.2), 0.0);
        assert!(width(Vec3::ZERO, Vec3::X * 0.2) > 0.15);
    }

    #[test]
    fn extruding_pulls_faces_to_the_pointer() {
        let extrude = ModelOperation::Extrude {
            distance: 0.,
            along: ExtrudeAlong::Together,
        };
        let (mut drag, view) = drag(extrude, Vec3::ZERO);
        drag.update(view.project(Vec3::Y * 0.4).unwrap(), &view, false);
        let ModelOperation::Extrude { distance, .. } = drag.order.operation else {
            panic!()
        };
        assert!((distance - 0.4).abs() < 1e-3, "{distance}");
    }
}
