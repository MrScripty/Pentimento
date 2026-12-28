//! Soft shadows of area lights.
//!
//! The engine draws depth around points of each light, where it finds a light source
//! that gives no light and casts shadows. Every four of them become one layer of a
//! texture, in which the shaders of all materials look how much of a light arrives.
//! While something moves, a light is seen from four points, which are drawn anew in
//! each frame. As soon as nothing moves, more points are added, one step per frame.
//! After that nothing is drawn any more until something changes.

pub(super) mod engine;
mod maps;
mod net;
#[cfg(test)]
mod tests;

use super::{SceneLight, picture};
use crate::{MainCamera, OrbitCamera};
use bevy::camera::visibility::{NoFrustumCulling, RenderLayers, VisibilitySystems};
use bevy::light::{NotShadowCaster, RectLight, SimulationLightSystems};
use bevy::math::{Affine3A, Vec3A};
use bevy::prelude::*;
use bevy::render::RenderApp;
use bevy::render::extract_resource::ExtractResource;
use pentimento_ipc::LightKind;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Most area lights that cast shadows at once. The interface names this number too.
pub(crate) const MOST_LIGHTS: usize = 16;
/// Points of a light in one layer of the texture, which are drawn in the same frame.
const POINTS: usize = 4;
/// Layers that all lights share in the viewport, and those for a picture.
const VIEW_LAYERS: u32 = 16;
const PICTURE_LAYERS: u32 = 32;
/// Most layers of one light in the viewport, and in a picture.
const VIEW_STEPS: u32 = 4;
const PICTURE_STEPS: u32 = net::MOST / POINTS as u32;
/// Frames that the renderer may need until a change has reached it completely.
const SETTLING: u32 = 4;
/// A frame that takes longer is followed by some that leave the shadows as they are.
const SLOW: f32 = 0.05;
const LONGEST_PAUSE: u32 = 8;
/// Metres before a point of a light in which nothing casts a shadow.
const NEAR: f32 = 0.01;

pub(super) use engine::{Shaders, change_shaders};

pub(super) struct AreaShadowsPlugin;

impl Plugin for AreaShadowsPlugin {
    fn build(&self, app: &mut App) {
        // Tests of the logic run without a renderer.
        if app.get_sub_app(RenderApp).is_none() {
            return;
        }
        app.init_resource::<Planner>()
            .init_resource::<Work>()
            .init_resource::<engine::Shaders>()
            .add_systems(Last, engine::change_shaders)
            .add_systems(
                PostUpdate,
                plan.after(TransformSystems::Propagate)
                    .after(VisibilitySystems::VisibilityPropagate)
                    .after(bevy::asset::AssetEventSystems)
                    .before(VisibilitySystems::CheckVisibility)
                    .before(SimulationLightSystems::UpdateBounds),
            )
            .add_plugins(maps::MapsPlugin);
    }
}

/// What the renderer does in this frame.
#[derive(Resource, Clone, Default, PartialEq, ExtractResource)]
#[extract_app(bevy::render::RenderApp)]
struct Work {
    /// Layers of four points each. Without any there are no shadows.
    layers: u32,
    /// Lights that there is room for.
    slots: u32,
    lights: Vec<Seen>,
    draw: Option<Draw>,
    /// What goes along when the texture is replaced by one with other places.
    kept: Vec<Kept>,
}

/// Maps of a light that move to another place, with its arriving light.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kept {
    from: Place,
    to: Place,
    /// Layers of four points each.
    layers: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    layer: u32,
    slot: u32,
}

/// A light, and which layers show what it sees.
#[derive(Clone, PartialEq)]
struct Seen {
    light: Entity,
    layer: u32,
    points: u32,
    /// Its part of the layers with arriving light.
    slot: u32,
}

/// Four points of a light whose depth is drawn.
#[derive(Clone, PartialEq)]
struct Draw {
    eyes: [Entity; POINTS],
    layer: u32,
    /// The light's right, its up and the way it shines.
    axes: Mat3,
    sides: Vec2,
    /// Whether this is only seen until the next frame.
    moving: bool,
    /// The entry of the light, for which arriving light has to be found out anew.
    seen: Option<usize>,
}

/// A light with shadows and its place in the texture.
#[derive(Clone, Debug, PartialEq)]
struct Slot {
    light: Entity,
    place: u64,
    /// Steps of four points that can be shown.
    steps: u32,
    /// How often the first step is still drawn anew after a change.
    again: u32,
}

impl Slot {
    fn new(light: Entity, place: u64) -> Self {
        Self {
            light,
            place,
            steps: 0,
            again: SETTLING,
        }
    }
}

/// What is known about the shadows that are shown.
#[derive(Resource, Default)]
pub(super) struct Planner {
    eyes: Vec<Entity>,
    slots: Vec<Option<Slot>>,
    /// Steps of each light when nothing moves.
    steps: u32,
    casters: u64,
    turn: usize,
    /// Frames until a changed light is drawn again, which rest a slow machine.
    pause: u32,
    drew: bool,
    for_picture: bool,
    /// What moves in this frame, because the lights share the layers in another way.
    kept: Vec<Kept>,
}

/// Steps for each light, and lights that there is room for.
fn room(lights: usize, for_picture: bool) -> (u32, usize) {
    let slots = lights.next_power_of_two();
    let (layers, most) = match for_picture {
        true => (PICTURE_LAYERS, PICTURE_STEPS),
        false => (VIEW_LAYERS, VIEW_STEPS),
    };
    ((layers / slots as u32).clamp(1, most), slots)
}

impl Planner {
    /// Give the lights their places, and note what changed. A light keeps its place as
    /// long as there is room.
    fn follow(&mut self, lights: &[(Entity, u64)], casters: u64, for_picture: bool) {
        let (steps, room) = room(lights.len(), for_picture);
        self.for_picture = for_picture;
        self.kept.clear();
        if (steps, room) != (self.steps, self.slots.len()) {
            self.share(lights, steps, room);
        }
        let changed = std::mem::replace(&mut self.casters, casters) != casters;
        for slot in &mut self.slots {
            let now = slot
                .as_ref()
                .and_then(|slot| lights.iter().find(|(light, _)| *light == slot.light));
            match (&mut *slot, now) {
                (Some(slot), Some((_, place))) => {
                    if changed || slot.place != *place {
                        slot.place = *place;
                        slot.again = SETTLING;
                    }
                }
                _ => *slot = None,
            }
        }
        for (light, place) in lights {
            if !self.slots.iter().flatten().any(|slot| slot.light == *light)
                && let Some(free) = self.slots.iter_mut().find(|slot| slot.is_none())
            {
                *free = Some(Slot::new(*light, *place));
            }
        }
    }

    /// Share the layers in another way. Shadows that are shown stay until they are
    /// drawn again, so nothing is seen of this.
    fn share(&mut self, lights: &[(Entity, u64)], steps: u32, room: usize) {
        let before = std::mem::replace(&mut self.slots, vec![None; room]);
        let old_steps = std::mem::replace(&mut self.steps, steps);
        let place = |index: usize, steps: u32| Place {
            layer: index as u32 * steps,
            slot: index as u32,
        };
        let shown = before.into_iter().enumerate();
        let shown = shown.filter_map(|(index, slot)| Some((index, slot?)));
        let shown = shown.filter(|(_, slot)| {
            slot.steps > 0 && lights.iter().any(|(light, _)| *light == slot.light)
        });
        // Those that have to move take what the others leave.
        let (staying, moving): (Vec<_>, Vec<_>) = shown.partition(|(index, _)| *index < room);
        for (index, mut slot) in staying.into_iter().chain(moving) {
            let free = match self.slots.get(index) {
                Some(None) => Some(index),
                _ => self.slots.iter().position(Option::is_none),
            };
            let Some(free) = free else {
                continue;
            };
            slot.steps = slot.steps.min(steps);
            self.kept.push(Kept {
                from: place(index, old_steps),
                to: place(free, steps),
                layers: slot.steps,
            });
            self.slots[free] = Some(slot);
        }
    }

    /// The light and the step to draw next: lights without any shadow first, then
    /// changed ones in turn, then finer steps of what is at rest.
    fn next(&mut self, ready: bool) -> Option<(usize, u32)> {
        let count = self.slots.len();
        let turn = self.turn;
        let order = (0..count).map(|i| (turn + 1 + i) % count);
        let slots = &self.slots;
        let find = |wanted: &dyn Fn(&Slot) -> bool| {
            let mut order = order.clone();
            order.find(|i| slots[*i].as_ref().is_some_and(wanted))
        };
        let most = self.steps;
        let index = find(&|slot| slot.steps == 0)
            .or_else(|| find(&|slot| slot.again > 0))
            .or_else(|| find(&|slot| ready && slot.steps < most))?;
        self.turn = index;
        self.drew = true;
        let slot = self.slots[index].as_mut()?;
        if slot.steps > 0 && slot.again == 0 {
            slot.steps += 1;
            return Some((index, slot.steps - 1));
        }
        // What was drawn before the change does not fit to the new first step.
        slot.steps = 1;
        slot.again = match ready {
            true => slot.again.saturating_sub(1),
            false => SETTLING,
        };
        Some((index, 0))
    }

    /// Whether to leave the shadows as they are, after a frame that drew some and took
    /// long. All that is drawn between two frames of the shadows then stays smooth.
    fn rest(&mut self, seconds: f32) -> bool {
        let drew = std::mem::take(&mut self.drew);
        if drew && seconds > SLOW && !self.for_picture {
            self.pause = ((seconds / SLOW) as u32).min(LONGEST_PAUSE);
        }
        let shown = self.slots.iter().flatten().all(|slot| slot.steps > 0);
        let rest = self.pause > 0 && shown;
        self.pause = self.pause.saturating_sub(1);
        rest
    }

    /// Whether all shadows are as fine as they become.
    fn finished(&self) -> bool {
        let mut slots = self.slots.iter().flatten();
        slots.all(|slot| slot.again == 0 && slot.steps == self.steps)
    }

    fn layer(&self, index: usize) -> u32 {
        index as u32 * self.steps
    }

    fn seen(&self) -> Vec<Seen> {
        let slots = self.slots.iter().enumerate();
        slots
            .filter_map(|(index, slot)| slot.as_ref().map(|slot| (index, slot)))
            .filter(|(_, slot)| slot.steps > 0)
            .map(|(index, slot)| Seen {
                light: slot.light,
                layer: self.layer(index),
                // Boxes of the net have one point each only for powers of two.
                points: POINTS as u32 * (1 << slot.steps.ilog2()),
                slot: index as u32,
            })
            .collect()
    }
}

/// Whether a picture shows the shadows of area lights as they should be.
pub(super) fn ready_for_picture(world: &World) -> bool {
    world
        .get_resource::<Planner>()
        .is_none_or(|planner| planner.slots.is_empty() || planner.for_picture && planner.finished())
}

fn sum_of(parts: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

fn bits(place: Affine3A) -> [u32; 12] {
    place.to_cols_array().map(f32::to_bits)
}

type Caster<'a> = (
    Entity,
    &'a Mesh3d,
    &'a GlobalTransform,
    &'a InheritedVisibility,
    Option<&'a RenderLayers>,
    Option<&'a MeshMaterial3d<StandardMaterial>>,
);

/// Everything that casts shadows.
#[derive(bevy::ecs::system::SystemParam)]
struct Casters<'w, 's> {
    objects: Query<'w, 's, Caster<'static>, (Without<NotShadowCaster>, Without<Eye>)>,
    materials: Res<'w, Assets<StandardMaterial>>,
    meshes: MessageReader<'w, 's, AssetEvent<Mesh>>,
    images: MessageReader<'w, 's, AssetEvent<Image>>,
    /// Paint reaches the graphics card without an event.
    painted: Option<Res<'w, crate::painting_system::DirtyTileUploadBuffer>>,
    /// Counts changes inside of meshes and pictures.
    changes: Local<'s, u64>,
}

impl Casters<'_, '_> {
    /// A number that is another one as soon as a shadow can be another one.
    fn sum(&mut self) -> u64 {
        let changed_meshes: Vec<AssetId<Mesh>> = self.meshes.read().filter_map(changed).collect();
        let painted = self.painted.iter().flat_map(|p| &p.canvases);
        let painted = painted.map(|canvas| canvas.image_id);
        let changed_images = self.images.read().filter_map(changed);
        let changed_images: Vec<AssetId<Image>> = changed_images.chain(painted).collect();
        let mut sum = 0u64;
        for (entity, mesh, place, visible, layers, material) in &self.objects {
            if !visible.get() || !RenderLayers::default().intersects(layers.unwrap_or_default()) {
                continue;
            }
            let material = material.and_then(|m| self.materials.get(&m.0));
            // Holes come from a picture only if the material is not opaque.
            let holes = material
                .filter(|m| m.alpha_mode != AlphaMode::Opaque)
                .map(|m| {
                    let picture = m.base_color_texture.as_ref().map(Handle::id);
                    if picture.is_some_and(|p| changed_images.contains(&p)) {
                        *self.changes += 1;
                    }
                    let cutoff = match m.alpha_mode {
                        AlphaMode::Mask(cutoff) => cutoff,
                        _ => 0.0,
                    };
                    let color = m.base_color.to_linear().to_f32_array();
                    // Where on the surface the holes of the picture are.
                    let laid = m.uv_transform.to_cols_array();
                    (
                        picture,
                        std::mem::discriminant(&m.alpha_mode),
                        cutoff.to_bits(),
                        color.map(f32::to_bits),
                        laid.map(f32::to_bits),
                    )
                });
            let sides = material.map(|m| m.cull_mode.map(|side| side as u32));
            if changed_meshes.contains(&mesh.0.id()) {
                *self.changes += 1;
            }
            let object = (entity, mesh.0.id(), bits(place.affine()), holes, sides);
            // Objects have no order.
            sum = sum.wrapping_add(sum_of(object));
        }
        sum_of((sum, *self.changes))
    }
}

fn changed<A: Asset>(event: &AssetEvent<A>) -> Option<AssetId<A>> {
    match event {
        AssetEvent::Added { id } | AssetEvent::Modified { id } => Some(*id),
        _ => None,
    }
}

type Light<'a> = (
    Entity,
    &'a SceneLight,
    &'a RectLight,
    &'a GlobalTransform,
    &'a InheritedVisibility,
);

struct Lamp {
    light: Entity,
    place: Affine3A,
    sides: Vec2,
    range: f32,
}

/// Lights with shadows. Among too many, those count that give the most light to what
/// the view turns around.
fn lamps(lights: &Query<Light, Without<Eye>>, around: Vec3) -> Vec<Lamp> {
    let mut found: Vec<(f32, Lamp)> = lights
        .iter()
        .filter(|(_, own, light, _, visible)| {
            own.settings.kind == LightKind::Area
                && own.settings.shadows
                && visible.get()
                && light.intensity > 0.0
        })
        .map(|(entity, _, light, place, _)| {
            let away = place.translation().distance_squared(around).max(0.01);
            let lamp = Lamp {
                light: entity,
                place: place.affine(),
                sides: Vec2::new(light.width, light.height),
                range: light.range,
            };
            (light.intensity / away, lamp)
        })
        .collect();
    found.sort_by(|(a, one), (b, other)| b.total_cmp(a).then(one.light.cmp(&other.light)));
    found.truncate(MOST_LIGHTS);
    found.into_iter().map(|(_, lamp)| lamp).collect()
}

/// A source of depth that gives no light. The engine draws its surroundings as for any
/// light with shadows.
#[derive(Component)]
struct Eye;

type EyePart<'a> = (
    &'a mut PointLight,
    &'a mut Transform,
    &'a mut GlobalTransform,
    &'a mut Visibility,
    &'a mut InheritedVisibility,
);

/// Decide what is drawn in this frame.
#[expect(clippy::too_many_arguments, reason = "systems name what they use")]
fn plan(
    mut commands: Commands,
    mut planner: ResMut<Planner>,
    mut work: ResMut<Work>,
    lights: Query<Light, Without<Eye>>,
    mut casters: Casters,
    mut eyes: Query<EyePart, With<Eye>>,
    mut others: Query<&mut PointLight, Without<Eye>>,
    cameras: Query<&OrbitCamera, With<MainCamera>>,
    renderer: Res<maps::Ready>,
    shaders: Res<engine::Shaders>,
    picture: Option<Res<picture::Drawing>>,
    time: Res<Time<Real>>,
) {
    let around = cameras.iter().next().map_or(Vec3::ZERO, |c| c.target);
    let lamps = match shaders.ready() {
        true => lamps(&lights, around),
        false => Vec::new(),
    };
    if lamps.is_empty() {
        if !planner.eyes.is_empty() {
            for eye in std::mem::take(&mut planner.eyes) {
                commands.entity(eye).despawn();
            }
            remind(&mut others);
        }
        planner.slots.clear();
        work.set_if_neq(Work::default());
        return;
    }
    let places: Vec<(Entity, u64)> = lamps
        .iter()
        .map(|lamp| {
            let own = [lamp.sides.x, lamp.sides.y, lamp.range].map(f32::to_bits);
            (lamp.light, sum_of((bits(lamp.place), own)))
        })
        .collect();
    planner.follow(&places, casters.sum(), picture.is_some());
    if planner.eyes.is_empty() {
        planner.eyes = (0..POINTS)
            .map(|_| {
                let source = PointLight {
                    color: Color::BLACK,
                    intensity: 0.0,
                    shadow_maps_enabled: true,
                    shadow_map_near_z: NEAR,
                    ..default()
                };
                commands
                    .spawn((Eye, source, Visibility::Hidden, NoFrustumCulling))
                    .id()
            })
            .collect();
        // They can be placed from the next frame on.
        work.set_if_neq(Work::default());
        return;
    }
    let next = match planner.rest(time.delta_secs()) {
        true => None,
        false => planner.next(renderer.get()),
    };
    let seen = planner.seen();
    let draw = next.and_then(|(index, step)| {
        let slot = planner.slots[index].as_ref()?;
        let lamp = lamps.iter().find(|lamp| lamp.light == slot.light)?;
        let turned = lamp.place.to_scale_rotation_translation().1;
        for (i, eye) in planner.eyes.iter().enumerate() {
            let own = net::point(step * POINTS as u32 + i as u32, lamp.sides);
            let at = lamp.place.translation + Vec3A::from(turned * own.extend(0.0));
            let (mut source, mut place, mut shown, ..) = eyes.get_mut(*eye).ok()?;
            let at = Transform::from_translation(at.into());
            place.set_if_neq(at);
            shown.set_if_neq(GlobalTransform::from(at));
            if source.range != lamp.range {
                source.range = lamp.range;
            }
        }
        Some(Draw {
            eyes: planner.eyes.as_slice().try_into().ok()?,
            layer: planner.layer(index) + step,
            sides: lamp.sides,
            moving: slot.again > 0,
            // Steps between powers of two change nothing yet.
            seen: (step + 1)
                .is_power_of_two()
                .then(|| seen.iter().position(|seen| seen.light == slot.light))
                .flatten(),
            axes: Mat3::from_cols(turned * Vec3::X, turned * Vec3::Y, turned * Vec3::NEG_Z),
        })
    });
    let mut switched = false;
    for (.., mut visibility, mut visible) in &mut eyes {
        let (chosen, now) = match draw.is_some() {
            true => (Visibility::Visible, InheritedVisibility::VISIBLE),
            false => (Visibility::Hidden, InheritedVisibility::HIDDEN),
        };
        visibility.set_if_neq(chosen);
        switched |= visible.set_if_neq(now);
    }
    if switched {
        remind(&mut others);
    }
    work.set_if_neq(Work {
        layers: planner.steps * planner.slots.len() as u32,
        lights: seen,
        slots: planner.slots.len() as u32,
        draw,
        kept: planner.kept.clone(),
    });
}

/// The engine keeps depth of point lights in one texture, and makes another one when
/// their number changes. It then only thinks of the lights that changed themselves.
fn remind(others: &mut Query<&mut PointLight, Without<Eye>>) {
    for mut light in others {
        light.set_changed();
    }
}

#[cfg(test)]
mod plan_tests {
    use super::*;

    fn lights(count: u32) -> Vec<(Entity, u64)> {
        let entity = |i| Entity::from_raw_u32(i).unwrap();
        (1..=count).map(|i| (entity(i), 7)).collect()
    }

    /// Draw until nothing is left, and count.
    fn settle(planner: &mut Planner) -> usize {
        let steps = std::iter::from_fn(|| planner.next(true));
        let drawn = steps.take(1000).count();
        assert!(planner.finished());
        drawn
    }

    #[test]
    fn nothing_is_drawn_at_rest() {
        let mut planner = Planner::default();
        planner.follow(&lights(2), 1, false);
        settle(&mut planner);
        planner.follow(&lights(2), 1, false);
        assert_eq!(planner.next(true), None);
        assert!(planner.seen().iter().all(|seen| seen.points == 16));
        planner.follow(&lights(2), 2, false);
        assert!(planner.next(true).is_some(), "an object moved");
        assert!(!planner.finished());
    }

    #[test]
    fn lights_share_what_there_is_room_for() {
        for (count, points) in [(1, 16), (4, 16), (5, 8), (8, 8), (9, 4), (16, 4)] {
            let mut planner = Planner::default();
            planner.follow(&lights(count), 1, false);
            settle(&mut planner);
            let seen = planner.seen();
            assert_eq!(seen.len(), count as usize);
            assert!(seen.iter().all(|seen| seen.points == points), "{count}");
            let mut layers: Vec<u32> = seen
                .iter()
                .flat_map(|seen| (seen.layer..).take(seen.points as usize / POINTS))
                .collect();
            let all = layers.len();
            layers.sort_unstable();
            layers.dedup();
            assert_eq!(layers.len(), all, "no layer belongs to two lights");
            assert!(layers.iter().all(|layer| *layer < VIEW_LAYERS));
        }
    }

    #[test]
    fn every_light_has_a_shadow_before_one_is_refined() {
        let mut planner = Planner::default();
        planner.follow(&lights(4), 1, false);
        for count in 1..=4 {
            planner.next(true);
            assert_eq!(planner.seen().len(), count);
        }
        // A light that moves does not wait for others that are at rest.
        settle(&mut planner);
        let mut moved = lights(4);
        moved[2].1 = 8;
        planner.follow(&moved, 1, false);
        assert_eq!(planner.next(true), Some((2, 0)));
        let points: Vec<u32> = planner.seen().iter().map(|seen| seen.points).collect();
        assert_eq!(points, [16, 16, 4, 16]);
    }

    #[test]
    fn shadows_stay_when_lights_come_and_go() {
        let mut planner = Planner::default();
        planner.follow(&lights(1), 1, false);
        settle(&mut planner);
        for (count, points) in [(2, 16), (3, 16), (5, 8), (9, 4)] {
            planner.follow(&lights(count), 1, false);
            let seen = planner.seen();
            assert!(seen.iter().all(|seen| seen.points == points), "{count}");
            assert_eq!(seen.len(), planner.kept.len());
            assert!(
                seen.len() * 2 >= count as usize,
                "only new ones are missing"
            );
            for (seen, kept) in seen.iter().zip(&planner.kept) {
                assert_eq!((seen.layer, seen.slot), (kept.to.layer, kept.to.slot));
                assert_eq!(kept.layers, points / POINTS as u32);
            }
            settle(&mut planner);
            planner.follow(&lights(count), 1, false);
            assert!(planner.kept.is_empty(), "they move once");
        }
        // The last two are left, and there are only two places.
        let last = lights(9).split_off(7);
        planner.follow(&last, 1, false);
        let seen: Vec<Entity> = planner.seen().iter().map(|seen| seen.light).collect();
        assert!(last.iter().all(|(light, _)| seen.contains(light)));
        let places: Vec<u32> = planner.kept.iter().map(|kept| kept.to.slot).collect();
        assert_eq!(places, [0, 1]);
        assert_eq!(planner.kept[1].from.slot, 8);
        settle(&mut planner);
        assert!(planner.seen().iter().all(|seen| seen.points == 16));
    }

    #[test]
    fn paint_counts_only_where_it_can_close_a_hole() {
        use crate::painting_system::{DirtyTileUpload, DirtyTileUploadBuffer};
        let mut world = World::new();
        world.init_resource::<Assets<StandardMaterial>>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Messages<AssetEvent<Mesh>>>();
        world.init_resource::<Messages<AssetEvent<Image>>>();
        world.init_resource::<DirtyTileUploadBuffer>();
        let picture = world.resource_mut::<Assets<Image>>().add(Image::default());
        let paint = StandardMaterial {
            base_color_texture: Some(picture.clone()),
            alpha_mode: AlphaMode::Mask(0.5),
            ..default()
        };
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let paint = materials.add(paint);
        let mesh = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
        world.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(paint.clone()),
            InheritedVisibility::VISIBLE,
        ));
        let mut casters = bevy::ecs::system::SystemState::<Casters>::new(&mut world);
        let mut sum = |world: &mut World| casters.get_mut(world).unwrap().sum();
        let stroke = |world: &mut World| {
            let tile = DirtyTileUpload {
                offset: (0, 0),
                size: (1, 1),
                data: [255; 4].into(),
            };
            let mut uploads = world.resource_mut::<DirtyTileUploadBuffer>();
            uploads.merge(picture.id(), vec![tile]);
        };
        let before = sum(&mut world);
        assert_eq!(sum(&mut world), before);
        stroke(&mut world);
        let after = sum(&mut world);
        assert_ne!(after, before);
        world
            .resource_mut::<DirtyTileUploadBuffer>()
            .canvases
            .clear();
        assert_eq!(sum(&mut world), after, "it is on the graphics card");
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        materials.get_mut(&paint).unwrap().alpha_mode = AlphaMode::Opaque;
        let solid = sum(&mut world);
        stroke(&mut world);
        assert_eq!(sum(&mut world), solid);
    }

    #[test]
    fn a_picture_waits_for_shadows_of_its_own() {
        let mut planner = Planner::default();
        planner.follow(&lights(1), 1, false);
        settle(&mut planner);
        planner.follow(&lights(1), 1, true);
        assert!(!planner.finished());
        settle(&mut planner);
        assert_eq!(planner.seen()[0].points, 64);
        // The view goes on with a part of them.
        planner.follow(&lights(1), 1, false);
        assert!(planner.finished());
        assert_eq!(planner.seen()[0].points, 16);
    }

    #[test]
    fn a_slow_machine_rests_between_shadows_but_shows_all() {
        let mut planner = Planner::default();
        planner.follow(&lights(1), 1, false);
        assert!(!planner.rest(1.0), "there is no shadow yet");
        planner.next(true);
        let rested = (0..100).take_while(|_| planner.rest(0.2)).count();
        assert_eq!(rested, 4);
        planner.next(true);
        assert!(!planner.rest(0.01));
    }
}
