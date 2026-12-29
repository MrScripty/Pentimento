//! Object-mode animation. Each curve edit goes through the same authoring
//! operation as a headless client. Scrubbing and playback only change a cursor.
use super::{Animation, Cursor};
use crate::look::history::{self, Subject};
use crate::project_assets::MeshDocument;
use crate::surface_cache::{fingerprint, size};
use crate::{CanvasPlane, OutboundUiMessages, Selectable, Selected};
use bevy::{camera::primitives::Aabb, ecs::change_detection::Tick, prelude::*};
use pentimento_ipc::{
    BevyToUi, EditMode, TimelineAction, TimelineBone, TimelineClip, TimelineShape, TimelineState,
    TimelineTrack,
};

mod guide;
mod transport;
use transport::{Playback, tick};

pub(crate) struct TimelinePlugin;
impl Plugin for TimelinePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Playback>()
            .init_resource::<Published>()
            .add_systems(Update, tick)
            .add_systems(Last, publish);
        guide::install(app);
    }
}

#[derive(Resource, Default)]
struct Published {
    wanted: bool,
    last: Option<Option<Source>>,
}

/// Inputs to one timeline snapshot. A stationary selection can have millions
/// of bind vertices and keys. Check the component versions before reading them.
#[derive(PartialEq)]
struct Source {
    generation: u64,
    object: Entity,
    selectable: Tick,
    unavailable: Option<&'static str>,
    playing: bool,
    animation: Option<Tick>,
    bounds: Option<Tick>,
    brush: Option<pentimento_ipc::WeightBrush>,
}

impl Source {
    fn read(world: &mut World) -> Option<Self> {
        let object = selected(world)?;
        let entity = world.entity(object);
        let animation = entity.get_ref::<Animation>().map(|a| a.last_changed());
        let bounds = if animation.is_none() {
            entity.get_ref::<Aabb>().map(|b| b.last_changed())
        } else {
            None
        };
        Some(Self {
            generation: crate::project_generation(world),
            object,
            selectable: entity.get_ref::<Selectable>()?.last_changed(),
            unavailable: unavailable(world, object),
            playing: world
                .get_resource::<Playback>()
                .is_some_and(|p| p.leads(object)),
            animation,
            bounds,
            brush: world
                .get_resource::<guide::Guide>()
                .filter(|g| g.object == object)
                .map(|g| g.brush),
        })
    }
}

pub(crate) fn request(world: &mut World) {
    *world.get_resource_or_init::<Published>() = Published {
        wanted: true,
        last: None,
    };
}

pub(crate) fn pause(world: &mut World) {
    if let Some(mut clock) = world.get_resource_mut::<Playback>() {
        clock.0 = None;
    }
}

fn selected(world: &mut World) -> Option<Entity> {
    if crate::edit_mode::current(world) != EditMode::None {
        return None;
    }
    let mut query = world.query_filtered::<Entity, (With<Selected>, With<Selectable>)>();
    let object = query.single(world).ok()?;
    world.get::<Mesh3d>(object).map(|_| object)
}

fn unavailable(world: &World, object: Entity) -> Option<&'static str> {
    if world.get::<CanvasPlane>(object).is_some() {
        return Some("Choose an object instead of a canvas.");
    }
    #[cfg(feature = "sculpting")]
    if world
        .get::<crate::sculpt_mode::SculptSurface>(object)
        .is_some()
    {
        return Some("This sculpt has editable levels. Make a triangle copy for animation.");
    }
    #[cfg(feature = "mesh_editing")]
    if world.get::<crate::ModelPolygons>(object).is_some() {
        return Some("This object has editable polygons. Make a triangle copy for animation.");
    }
    #[cfg(all(feature = "mesh_painting", feature = "sculpting"))]
    if crate::painted_height::baking(world, object) {
        return Some("Wait for painted height to finish baking.");
    }
    None
}

fn mesh(world: &World, object: Entity) -> Result<&Mesh, String> {
    world
        .get::<Mesh3d>(object)
        .and_then(|m| world.get_resource::<Assets<Mesh>>()?.get(&m.0))
        .ok_or_else(|| "The selected mesh is unavailable".into())
}

/// Replace the contents of the owned asset. Bounds, picking and the paint
/// surface are refreshed by the ordinary mesh change systems.
fn replace(world: &mut World, object: Entity, next: Mesh) -> Result<Mesh, String> {
    let id = world
        .get::<Mesh3d>(object)
        .ok_or("The object is gone")?
        .0
        .id();
    let mut meshes = world.resource_mut::<Assets<Mesh>>();
    let mut current = meshes.get_mut(id).ok_or("The mesh is gone")?;
    let previous = std::mem::replace(&mut *current, next);
    drop(current);
    world.entity_mut(object).remove::<Aabb>();
    Ok(previous)
}

fn swap_rig(world: &mut World, object: Entity, next: Option<Animation>) -> Option<Animation> {
    let mut entity = world.entity_mut(object);
    let before = entity.take::<Animation>();
    if let Some(rig) = next {
        entity.insert(rig);
    }
    before
}

/// A play operation and a continuous scrub each occupy a single undo step.
/// Only structural edits hold the previous mesh and rig.
pub(crate) enum Change {
    Time(Vec<(Entity, Option<Cursor>)>),
    Rig {
        object: Entity,
        before: Option<Animation>,
        asset: Mesh,
        expected: u64,
    },
}

impl Change {
    pub(crate) fn bytes(&self) -> usize {
        match self {
            Self::Time(poses) => poses
                .iter()
                .map(|p| size_of_val(p) + p.1.as_ref().map_or(0, |c| c.clip.len()))
                .sum(),
            Self::Rig { asset, before, .. } => {
                let mut bytes = size(asset) as usize;
                if let Some(a) = before {
                    bytes += 12 * (a.bind.len() + a.normals.as_ref().map_or(0, Vec::len))
                        + 32 * a.rig.weights.len();
                    for shape in &a.rig.shapes {
                        bytes += 12 * (shape.deltas.len() + shape.normals.len());
                    }
                    for track in a.rig.clips.iter().flat_map(|c| &c.tracks) {
                        bytes += 4 * (track.times.len() + track.values.len());
                    }
                }
                bytes
            }
        }
    }

    pub(crate) fn exchange(&mut self, world: &mut World) -> Result<(), String> {
        match self {
            Self::Time(poses) => transport::exchange(world, poses)?,
            Self::Rig {
                object,
                before,
                asset,
                expected,
            } => {
                if fingerprint(mesh(world, *object)?) != *expected
                    || unavailable(world, *object).is_some()
                {
                    return Err("Cannot restore the animation because its mesh changed".into());
                }
                let id = world
                    .get::<Mesh3d>(*object)
                    .ok_or("The object is gone")?
                    .0
                    .id();
                let mut meshes = world.resource_mut::<Assets<Mesh>>();
                let mut current = meshes.get_mut(id).ok_or("The mesh is gone")?;
                std::mem::swap(&mut *current, asset);
                *expected = fingerprint(&current);
                drop(current);
                *before = swap_rig(world, *object, before.take());
                world.entity_mut(*object).remove::<Aabb>();
            }
        }
        Ok(())
    }
}

pub(crate) fn target(world: &mut World, id: &str) -> Result<Entity, String> {
    let object = selected(world)
        .filter(|e| world.get::<Selectable>(*e).is_some_and(|s| s.id == id))
        .ok_or("Select the same single object before editing its animation")?;
    if let Some(reason) = unavailable(world, object) {
        return Err(reason.into());
    }
    Ok(object)
}

fn apply(world: &mut World, id: &str, action: &TimelineAction) -> Result<(), String> {
    let object = target(world, id)?;
    if !matches!(action, TimelineAction::PreviewWeights { .. }) {
        pause(world);
    }
    match action {
        TimelineAction::PreviewWeights { brush } => guide::show(world, object, *brush)?,
        TimelineAction::Edit { edit } => {
            let mut geometry = MeshDocument::capture(mesh(world, object)?)?;
            let next = Animation::edited(world.get(object), &mut geometry, edit.clone())?;
            let new_mesh = geometry.restore();
            let expected = fingerprint(&new_mesh);
            let asset = replace(world, object, new_mesh)?;
            let before = swap_rig(world, object, next);
            let change = Change::Rig {
                object,
                before,
                asset,
                expected,
            };
            history::record(
                world,
                Subject::Once,
                history::Change::Timeline(Box::new(change)),
            );
        }
        TimelineAction::Seek { clip, seconds } => {
            transport::seek(world, object, clip, *seconds, &[])?
        }
        TimelineAction::SeekTogether {
            clip,
            seconds,
            additional,
        } => transport::seek(world, object, clip, *seconds, additional)?,
        TimelineAction::Rest => transport::rest(world, object)?,
        TimelineAction::Play { clip } => transport::play(world, object, clip, &[])?,
        TimelineAction::PlayTogether { clip, additional } => {
            transport::play(world, object, clip, additional)?
        }
        TimelineAction::Pause => {}
    }
    Ok(())
}

fn timing(world: &World, object: Entity, name: &str) -> Result<(f32, f32), String> {
    let animation = world
        .get::<Animation>(object)
        .ok_or("Choose an animated object")?;
    let clip = animation
        .rig
        .clips
        .iter()
        .find(|clip| clip.name == name)
        .ok_or("Unknown animation clip")?;
    let time = animation
        .cursor
        .as_ref()
        .filter(|c| c.clip == name)
        .map_or(0., |c| c.seconds);
    Ok((time, clip.duration()))
}

/// Collect only on demand. Editing a single key or advancing the playhead
/// must never rescan all of the other animated objects in the project.
pub(crate) fn list_clips(world: &mut World, object: &str) {
    use pentimento_ipc::{AnimatedObject, ClipSummary, SequenceClips};
    let mut actors = world.query::<(&Selectable, &Animation, Option<&Name>, Option<&Visibility>)>();
    let mut others: Vec<_> = actors
        .iter(world)
        .filter(|(item, a, _, visible)| {
            item.id != object && *visible != Some(&Visibility::Hidden) && !a.rig.clips.is_empty()
        })
        .map(|(item, a, name, _)| AnimatedObject {
            id: item.id.clone(),
            name: name.map_or("Object", Name::as_str).into(),
            current: a.cursor.as_ref().map(|c| c.clip.clone()),
            clips: a
                .rig
                .clips
                .iter()
                .map(|c| ClipSummary {
                    name: c.name.clone(),
                    end: c.duration(),
                })
                .collect(),
        })
        .collect();
    others.sort_unstable_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    let response = SequenceClips {
        generation: crate::project_generation(world).to_string(),
        object: object.into(),
        others,
    };
    if let Some(mut out) = world.get_resource_mut::<OutboundUiMessages>() {
        out.send(BevyToUi::SequenceClips(response));
    }
}

fn error(world: &mut World, message: String) {
    if let Some(mut out) = world.get_resource_mut::<OutboundUiMessages>() {
        out.send(BevyToUi::Error {
            code: "animation_rejected".into(),
            message,
        });
    }
}

pub(crate) fn dispatch(world: &mut World, id: &str, action: &TimelineAction) {
    if let Err(message) = apply(world, id, action) {
        error(world, message);
    }
}

fn snapshot(world: &World, source: &Source) -> Option<TimelineState> {
    let object = source.object;
    let mut state = TimelineState {
        weight_preview: None,
        object: world.get::<Selectable>(object)?.id.clone(),
        unavailable: source.unavailable.map(str::to_string),
        bones: Vec::new(),
        shapes: Vec::new(),
        clips: Vec::new(),
        clip: None,
        seconds: 0.,
        playing: source.playing,
        center: [0.; 3],
        extent: [1.; 3],
    };
    if state.unavailable.is_some() {
        return Some(state);
    }
    if let Some(a) = world.get::<Animation>(object) {
        let frame = a.rig.sample_checked(a.cursor.as_ref()).ok()?;
        state.weight_preview = source.brush.and_then(|brush| a.weight_preview(brush).ok());
        state.seconds = frame.seconds;
        state.clip = a.cursor.as_ref().map(|c| c.clip.clone());
        state.bones = a
            .rig
            .bones
            .iter()
            .zip(frame.bones)
            .map(|(bone, pose)| TimelineBone {
                name: bone.name.clone(),
                parent: bone.parent,
                translation: pose.translation,
                rotation: pose.rotation,
                scale: pose.scale,
            })
            .collect();
        state.shapes = a
            .rig
            .shapes
            .iter()
            .zip(frame.shapes)
            .map(|(shape, weight)| TimelineShape {
                name: shape.name.clone(),
                weight,
            })
            .collect();
        state.clips = a
            .rig
            .clips
            .iter()
            .map(|clip| {
                let mut keys: Vec<_> = clip
                    .tracks
                    .iter()
                    .flat_map(|t| t.times.iter().copied())
                    .collect();
                keys.sort_by(f32::total_cmp);
                keys.dedup();
                TimelineClip {
                    name: clip.name.clone(),
                    keys,
                    tracks: clip
                        .tracks
                        .iter()
                        .map(|track| TimelineTrack {
                            target: track.target,
                            interpolation: track.interpolation,
                            keys: track.times.clone(),
                            tangents: a
                                .cursor
                                .as_ref()
                                .filter(|cursor| cursor.clip == clip.name)
                                .and_then(|cursor| track.tangents(cursor.seconds)),
                        })
                        .collect(),
                }
            })
            .collect();
        let (lo, hi) = a.bind.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), p| (lo.min((*p).into()), hi.max((*p).into())),
        );
        state.center = ((lo + hi) * 0.5).to_array();
        state.extent = (hi - lo).to_array();
    } else if let Some(bounds) = world.get::<Aabb>(object) {
        state.center = bounds.center.to_array();
        state.extent = (bounds.half_extents * 2.).to_array();
    }
    Some(state)
}

fn publish(world: &mut World) {
    if !world.resource::<Published>().wanted || !world.contains_resource::<OutboundUiMessages>() {
        return;
    }
    let source = Source::read(world);
    if world.contains_resource::<guide::Guide>()
        && !source
            .as_ref()
            .is_some_and(|s| s.brush.is_some() && s.animation.is_some() && s.unavailable.is_none())
    {
        world.remove_resource::<guide::Guide>();
    }
    if world.resource::<Published>().last.as_ref() == Some(&source) {
        return;
    }
    let state = source.as_ref().and_then(|s| snapshot(world, s));
    world
        .resource_mut::<OutboundUiMessages>()
        .send(BevyToUi::TimelineChanged(state.map(Box::new)));
    world.resource_mut::<Published>().last = Some(source);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pentimento_ipc::{AnimationEdit, AnimationTarget, PrimitiveType};

    fn state(world: &mut World) -> Option<TimelineState> {
        let source = Source::read(world)?;
        snapshot(world, &source)
    }

    fn setup() -> (World, Entity) {
        let mut world = World::new();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Time>();
        world.init_resource::<Playback>();
        world.init_resource::<OutboundUiMessages>();
        let cube = crate::add_object::primitive(PrimitiveType::Cube);
        let handle = world.resource_mut::<Assets<Mesh>>().add(cube);
        let entity = world
            .spawn((Mesh3d(handle), Selected, Selectable { id: "box".into() }))
            .id();
        (world, entity)
    }

    fn edit(world: &mut World, edit: AnimationEdit) {
        apply(world, "box", &TimelineAction::Edit { edit }).unwrap();
    }

    fn animate(world: &mut World) {
        edit(
            world,
            AnimationEdit::Joint {
                name: "Root".into(),
                parent: None,
                position: [0.; 3],
                radius: 1.,
            },
        );
        for seconds in [0., 1.] {
            edit(
                world,
                AnimationEdit::Key {
                    clip: "Lift".into(),
                    seconds,
                    target: AnimationTarget::Translation(0),
                    values: vec![0., seconds, 0.],
                    interpolation: None,
                },
            );
        }
    }

    #[test]
    fn clip_picker_lists_other_visible_actors_with_their_active_clips_only_on_request() {
        let (mut world, object) = setup();
        request(&mut world);
        animate(&mut world);
        let a = world.get::<Animation>(object).unwrap().clone();
        for (id, visibility) in [
            ("behind", Visibility::Hidden),
            ("b", Visibility::Visible),
            ("a", Visibility::Inherited),
        ] {
            let mut rig = a.clone();
            if id == "a" {
                rig.cursor = None;
            }
            world.spawn((
                Selectable { id: id.into() },
                rig,
                Name::new("Leaf"),
                visibility,
            ));
        }
        publish(&mut world);
        let drain = |world: &mut World| {
            world
                .resource_mut::<OutboundUiMessages>()
                .drain()
                .into_iter()
                .filter_map(|m| match m {
                    BevyToUi::SequenceClips(c) => Some(c),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(drain(&mut world).is_empty());
        list_clips(&mut world, "box");
        let catalogs = drain(&mut world);
        assert_eq!(catalogs.len(), 1);
        let catalog = &catalogs[0];
        assert_eq!(catalog.object, "box");
        let [first, last] = catalog.others.as_slice() else {
            panic!("{catalog:?}")
        };
        assert_eq!((&*first.id, &*last.id), ("a", "b"));
        assert_eq!(first.current, None);
        assert_eq!(last.current.as_deref(), Some("Lift"));
        assert_eq!(last.clips[0].end, 1.);
        world.increment_change_tick();
        publish(&mut world);
        assert!(drain(&mut world).is_empty());
    }

    #[test]
    fn skin_preview_is_transient_and_tracks_transfers_and_history() {
        let (mut world, object) = setup();
        animate(&mut world);
        edit(
            &mut world,
            AnimationEdit::Joint {
                name: "Tip".into(),
                parent: Some(0),
                position: [0., 0.5, 0.],
                radius: 2.,
            },
        );
        edit(
            &mut world,
            AnimationEdit::Key {
                clip: "Lift".into(),
                seconds: 1.,
                target: AnimationTarget::Translation(1),
                values: vec![0., 1., 0.],
                interpolation: None,
            },
        );
        let brush = pentimento_ipc::WeightBrush {
            source: 0,
            destination: 1,
            amount: 0.5,
            center: [0., 0.5, 0.],
            radius: 1.,
            hardness: 1.,
        };
        let before = fingerprint(mesh(&world, object).unwrap());
        request(&mut world);
        apply(
            &mut world,
            "box",
            &TimelineAction::PreviewWeights { brush: Some(brush) },
        )
        .unwrap();
        publish(&mut world);
        let read = |world: &mut World| state(world).unwrap().weight_preview.unwrap();
        let preview = read(&mut world);
        assert_eq!(preview.vertices, 24);
        assert_eq!(preview.affected, 12);
        assert!(preview.mean_transfer > 0.);
        assert_eq!(fingerprint(mesh(&world, object).unwrap()), before);
        edit(&mut world, brush.transfer());
        let after = fingerprint(mesh(&world, object).unwrap());
        assert_ne!(before, after);
        let next = read(&mut world);
        assert_eq!(next.mean_transfer, preview.mean_transfer * 0.5);
        assert!(history::undo(&mut world));
        assert_eq!(fingerprint(mesh(&world, object).unwrap()), before);
        assert_eq!(read(&mut world), preview);
        assert!(history::redo(&mut world));
        assert_eq!(fingerprint(mesh(&world, object).unwrap()), after);
        assert_eq!(read(&mut world), next);
        apply(
            &mut world,
            "box",
            &TimelineAction::PreviewWeights { brush: None },
        )
        .unwrap();
        assert!(state(&mut world).unwrap().weight_preview.is_none());
        apply(
            &mut world,
            "box",
            &TimelineAction::PreviewWeights { brush: Some(brush) },
        )
        .unwrap();
        world.entity_mut(object).remove::<Selected>();
        publish(&mut world);
        assert!(!world.contains_resource::<guide::Guide>());
    }

    #[test]
    fn together_scrubs_and_plays_to_the_longest_key_as_one_undoable_pose() {
        use pentimento_ipc::ClipPlayback;
        let (mut world, lead) = setup();
        animate(&mut world);
        let mut second = world.get::<Animation>(lead).unwrap().clone();
        second.cursor = None;
        second.rig.clips[0].name = "Rise".into();
        second.rig.clips[0].tracks[0].times[1] = 2.;
        let shape = crate::add_object::primitive(PrimitiveType::Cube);
        let handle = world.resource_mut::<Assets<Mesh>>().add(shape);
        let other = world
            .spawn((Mesh3d(handle), Selectable { id: "leaf".into() }, second))
            .id();
        let poses = |w: &World| {
            [lead, other].map(|entity| {
                (
                    w.get::<Animation>(entity).unwrap().cursor.clone(),
                    fingerprint(mesh(w, entity).unwrap()),
                )
            })
        };
        let initial = poses(&world);
        let leaf = ClipPlayback {
            id: "leaf".into(),
            clip: "Rise".into(),
        };
        let seek = |seconds, additional| TimelineAction::SeekTogether {
            clip: "Lift".into(),
            seconds,
            additional,
        };
        for choices in [
            vec![leaf.clone(), leaf.clone()],
            vec![ClipPlayback {
                clip: "Gone".into(),
                ..leaf.clone()
            }],
            vec![ClipPlayback {
                id: "missing".into(),
                ..leaf.clone()
            }],
            vec![ClipPlayback {
                id: "box".into(),
                ..leaf.clone()
            }],
        ] {
            assert!(apply(&mut world, "box", &seek(0.5, choices)).is_err());
            assert_eq!(poses(&world), initial);
        }
        world.entity_mut(other).insert(Visibility::Hidden);
        let two = |t| seek(t, vec![leaf.clone()]);
        assert!(apply(&mut world, "box", &two(0.5)).is_err());
        world.entity_mut(other).insert(Visibility::Visible);
        let bind = world
            .get_mut::<Animation>(other)
            .unwrap()
            .bind
            .pop()
            .unwrap();
        assert!(apply(&mut world, "box", &two(0.5)).is_err());
        assert_eq!(poses(&world), initial, "Even the last pose can fail");
        world.get_mut::<Animation>(other).unwrap().bind.push(bind);
        apply(&mut world, "box", &seek(0.25, vec![])).unwrap();
        let solo = poses(&world);
        assert_eq!(initial[1], solo[1]);
        for t in [0.4, 0.5] {
            apply(&mut world, "box", &two(t)).unwrap();
        }
        let both = poses(&world);
        assert_ne!(solo[0].1, both[0].1);
        assert_ne!(solo[1].1, both[1].1);
        assert!(history::undo(&mut world));
        assert_eq!(
            poses(&world),
            solo,
            "Solo and group scrubs must stay separate"
        );
        assert!(history::redo(&mut world));
        assert_eq!(poses(&world), both);
        apply(
            &mut world,
            "box",
            &TimelineAction::PlayTogether {
                clip: "Lift".into(),
                additional: vec![leaf],
            },
        )
        .unwrap();
        world
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_secs(1));
        tick(&mut world);
        let at = state(&mut world).unwrap();
        assert!(at.playing);
        assert_eq!(at.seconds, 1.5);
        assert_eq!(at.bones[0].translation[1], 1., "Shorter clip holds");
        let moving = poses(&world);
        tick(&mut world);
        let end = poses(&world);
        assert!(!state(&mut world).unwrap().playing);
        for (cursor, _) in &end {
            assert_eq!(cursor.as_ref().unwrap().seconds, 2.);
        }
        assert_eq!(end[0].1, moving[0].1);
        assert_ne!(end[1].1, moving[1].1);
        assert!(history::undo(&mut world));
        assert_eq!(poses(&world), both);
        assert!(history::redo(&mut world));
        assert_eq!(poses(&world), end);
    }

    #[test]
    fn seek_and_play_have_independent_undo_and_restore_the_exact_mesh() {
        let (mut world, object) = setup();
        let before = fingerprint(mesh(&world, object).unwrap());
        animate(&mut world);
        let end = fingerprint(mesh(&world, object).unwrap());
        assert_ne!(before, end);
        for seconds in [0.1, 0.25] {
            apply(
                &mut world,
                "box",
                &TimelineAction::Seek {
                    clip: "Lift".into(),
                    seconds,
                },
            )
            .unwrap();
        }
        let part = fingerprint(mesh(&world, object).unwrap());
        assert_ne!(part, end);
        apply(
            &mut world,
            "box",
            &TimelineAction::Play {
                clip: "Lift".into(),
            },
        )
        .unwrap();
        world
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_millis(250));
        tick(&mut world);
        let shown = state(&mut world).unwrap();
        assert_eq!(shown.seconds, 0.5);
        assert_eq!(shown.bones[0].translation, [0., 0.5, 0.]);
        assert!(shown.playing);
        assert!(history::undo(&mut world));
        assert_eq!(fingerprint(mesh(&world, object).unwrap()), part);
        assert!(!state(&mut world).unwrap().playing);
        assert!(history::undo(&mut world));
        assert_eq!(fingerprint(mesh(&world, object).unwrap()), end);
        for _ in 0..3 {
            assert!(history::undo(&mut world));
        }
        assert_eq!(fingerprint(mesh(&world, object).unwrap()), before);
        assert!(world.get::<Animation>(object).is_none());
        for _ in 0..5 {
            assert!(history::redo(&mut world));
        }
        assert_eq!(state(&mut world).unwrap().seconds, 0.5);
    }

    #[test]
    fn idle_timeline_refreshes_bounds_pose_clip_history_and_explicit_requests() {
        fn poll(world: &mut World) -> Vec<BevyToUi> {
            world.increment_change_tick();
            publish(world);
            world.increment_change_tick();
            world
                .resource_mut::<OutboundUiMessages>()
                .drain()
                .into_iter()
                .filter(|m| matches!(m, BevyToUi::TimelineChanged(_)))
                .collect()
        }
        let (mut world, object) = setup();
        request(&mut world);
        assert_eq!(poll(&mut world).len(), 1);
        assert!(poll(&mut world).is_empty());
        world
            .entity_mut(object)
            .insert(Aabb::from_min_max(Vec3::ZERO, Vec3::splat(4.)));
        assert!(
            matches!(&poll(&mut world)[..], [BevyToUi::TimelineChanged(Some(s))] if s.center == [2.; 3])
        );
        animate(&mut world);
        assert!(
            matches!(&poll(&mut world)[..], [BevyToUi::TimelineChanged(Some(s))] if s.seconds == 1.)
        );
        assert!(poll(&mut world).is_empty());
        edit(
            &mut world,
            AnimationEdit::RenameClip {
                clip: "Lift".into(),
                name: "High".into(),
            },
        );
        assert!(
            matches!(&poll(&mut world)[..], [BevyToUi::TimelineChanged(Some(s))] if s.clips[0].name == "High")
        );
        assert!(history::undo(&mut world));
        assert!(
            matches!(&poll(&mut world)[..], [BevyToUi::TimelineChanged(Some(s))] if s.clips[0].name == "Lift")
        );
        apply(
            &mut world,
            "box",
            &TimelineAction::Play {
                clip: "Lift".into(),
            },
        )
        .unwrap();
        assert!(
            matches!(&poll(&mut world)[..], [BevyToUi::TimelineChanged(Some(s))] if s.playing && s.seconds==0.)
        );
        pause(&mut world);
        assert!(
            matches!(&poll(&mut world)[..], [BevyToUi::TimelineChanged(Some(s))] if !s.playing)
        );
        assert!(poll(&mut world).is_empty());
        request(&mut world);
        assert_eq!(poll(&mut world).len(), 1);
        world.entity_mut(object).remove::<Selected>();
        assert!(matches!(
            &poll(&mut world)[..],
            [BevyToUi::TimelineChanged(None)]
        ));
        assert!(poll(&mut world).is_empty());
    }

    #[test]
    #[ignore = "timing an idle editor with a large bind mesh"]
    fn idle_timeline_cost() {
        let (mut world, object) = setup();
        animate(&mut world);
        let count = 1_048_576;
        let mut animation = world.get_mut::<Animation>(object).unwrap();
        let bind = animation.bind.clone();
        animation.bind = bind.iter().cycle().copied().take(count).collect();
        let base = animation.rig.clips[0].clone();
        animation.rig.clips = (0..64)
            .map(|take| {
                let mut clip = base.clone();
                clip.name = format!("Take {take}");
                clip.tracks[0].times = (0..256).map(|i| i as f32 / 24.).collect();
                clip.tracks[0].values = (0..256).flat_map(|i| [0., i as f32 / 256., 0.]).collect();
                clip
            })
            .collect();
        animation.cursor = Some(Cursor {
            clip: "Take 0".into(),
            seconds: 1.,
        });
        request(&mut world);
        publish(&mut world);
        let messages = world.resource_mut::<OutboundUiMessages>().drain();
        assert!(matches!(&messages[..], [BevyToUi::TimelineChanged(Some(s))] if s.clips.len()==64));
        let mut times = Vec::new();
        for _ in 0..100 {
            world.increment_change_tick();
            let start = web_time::Instant::now();
            publish(&mut world);
            times.push(start.elapsed());
        }
        times.sort();
        assert!(
            world
                .resource_mut::<OutboundUiMessages>()
                .drain()
                .is_empty()
        );
        println!(
            "Idle timeline, {count} bind vertices and 16,384 keys, 100 updates. Median {:?}, max {:?}",
            times[50], times[99]
        );
    }

    #[test]
    fn changed_selection_stops_play_and_rejects_delayed_commands() {
        let (mut world, object) = setup();
        animate(&mut world);
        apply(
            &mut world,
            "box",
            &TimelineAction::Play {
                clip: "Lift".into(),
            },
        )
        .unwrap();
        let handle = world.get::<Mesh3d>(object).unwrap().clone();
        world.entity_mut(object).remove::<Selected>();
        let other = world
            .spawn((handle, Selected, Selectable { id: "other".into() }))
            .id();
        tick(&mut world);
        assert!(world.resource::<Playback>().0.is_none());
        dispatch(
            &mut world,
            "box",
            &TimelineAction::Edit {
                edit: AnimationEdit::Freeze,
            },
        );
        assert!(world.get::<Animation>(object).is_some());
        assert!(world.get::<Animation>(other).is_none());
        request(&mut world);
        publish(&mut world);
        publish(&mut world);
        let messages = world.resource_mut::<OutboundUiMessages>().drain();
        assert!(
            matches!(&messages[..], [BevyToUi::Error { .. }, BevyToUi::TimelineChanged(Some(state))] if state.object=="other")
        );
    }
}
