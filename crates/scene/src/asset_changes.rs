//! Which assets of a store changed.
//!
//! Bevy marks a whole store as changed when any asset in it is touched, and once more
//! when it hands out the messages about that. Looking at large pictures and meshes each
//! time would stall every frame in which something else is drawn. The messages name what
//! changed, but they come at the end of a frame. Until then nobody can say what a change
//! was, and everything has to be looked at.

use bevy::asset::{AssetEventSystems, AssetTrackingSystems};
use bevy::ecs::change_detection::Tick;
use bevy::ecs::message::MessageCursor;
use bevy::prelude::*;
use std::collections::{HashMap, HashSet};

#[derive(Resource)]
pub(crate) struct Changes<A: Asset> {
    /// The change of the store up to which the messages have told everything.
    told: Option<Tick>,
    /// What they named since [`Changes::forget`].
    changed: HashSet<AssetId<A>>,
    /// Changes whose messages are still to come, and which need no look.
    own: HashMap<AssetId<A>, usize>,
}

impl<A: Asset> Default for Changes<A> {
    fn default() -> Self {
        Self {
            told: None,
            changed: HashSet::new(),
            own: HashMap::new(),
        }
    }
}

impl<A: Asset> Changes<A> {
    /// Whether the messages name every change of a store that was last touched at `tick`.
    pub fn are_told(&self, tick: Tick) -> bool {
        self.told == Some(tick)
    }
    pub fn contains(&self, id: AssetId<A>) -> bool {
        self.changed.contains(&id)
    }
    pub fn forget(&mut self) {
        self.changed.clear();
    }
    /// Know nothing, so that everything is looked at after any change.
    #[cfg(test)]
    pub fn doubt(&mut self) {
        self.told = None;
    }
    /// The caller has just changed this asset once through [`Assets::get_mut`] and knows
    /// what it holds. Any further change in the same frame is still noticed.
    pub fn is_own(&mut self, id: AssetId<A>) {
        *self.own.entry(id).or_default() += 1;
    }
}

/// Follow the changes of a store.
pub(crate) fn follow<A: Asset>(app: &mut App) {
    app.init_resource::<Changes<A>>()
        .add_systems(
            PreUpdate,
            drop_unused::<A>
                .before(AssetTrackingSystems)
                .run_if(resource_exists::<AssetServer>.and_then(resource_exists::<Assets<A>>)),
        )
        .add_systems(
            PostUpdate,
            listen::<A>.after(AssetEventSystems).run_if(
                resource_exists::<Messages<AssetEvent<A>>>.and_then(resource_exists::<Assets<A>>),
            ),
        );
}

/// Remove assets that nobody uses, which Bevy would do next. Done by itself, it is known
/// to be all that happened to the store.
pub(crate) fn drop_unused<A: Asset>(world: &mut World) {
    let tick = |world: &World| world.resource_ref::<Assets<A>>().last_changed();
    let before = tick(world);
    if !world.resource::<Changes<A>>().are_told(before) {
        return;
    }
    if world.run_system_cached(Assets::<A>::track_assets).is_ok() {
        let after = tick(world);
        world.resource_mut::<Changes<A>>().told = Some(after);
    }
}

/// Read the messages of a frame.
pub(crate) fn listen<A: Asset>(
    assets: Res<Assets<A>>,
    messages: Res<Messages<AssetEvent<A>>>,
    mut cursor: Local<MessageCursor<AssetEvent<A>>>,
    mut changes: ResMut<Changes<A>>,
) {
    let mut named: HashMap<AssetId<A>, usize> = HashMap::new();
    for message in cursor.read(&messages) {
        let (AssetEvent::Added { id }
        | AssetEvent::Modified { id }
        | AssetEvent::Removed { id }
        | AssetEvent::Unused { id }
        | AssetEvent::LoadedWithDependencies { id }) = message;
        *named.entry(*id).or_default() += 1;
    }
    let own = std::mem::take(&mut changes.own);
    if named.is_empty() {
        return;
    }
    for (id, count) in named {
        if count > own.get(&id).copied().unwrap_or(0) {
            changes.changed.insert(id);
        }
    }
    // Handing out messages touches the store. If nothing did so afterwards, there is no
    // change without a message.
    if assets.last_changed() == messages.last_changed() {
        changes.told = Some(assets.last_changed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Asset, TypePath)]
    struct Number(u32);

    /// Changes the number in the last schedule of a frame, when messages are out already.
    #[derive(Resource, Default)]
    struct Late(Option<Handle<Number>>);

    fn app() -> (App, [Handle<Number>; 2]) {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Number>()
            .init_resource::<Late>()
            .add_systems(
                Last,
                |mut late: ResMut<Late>, mut numbers: ResMut<Assets<Number>>| {
                    if let Some(id) = late.0.take() {
                        numbers.get_mut(&id).unwrap().0 += 1;
                    }
                },
            );
        follow::<Number>(&mut app);
        let mut numbers = app.world_mut().resource_mut::<Assets<Number>>();
        let handles = [1, 2].map(|n| numbers.add(Number(n)));
        app.update();
        app.world_mut().resource_mut::<Changes<Number>>().forget();
        (app, handles)
    }
    /// Whether everything is told, and which of the two have changed.
    fn known(app: &App, handles: &[Handle<Number>; 2]) -> (bool, [bool; 2]) {
        let changes = app.world().resource::<Changes<Number>>();
        let tick = app.world().resource_ref::<Assets<Number>>().last_changed();
        let changed = [0, 1].map(|i| changes.contains(handles[i].id()));
        (changes.are_told(tick), changed)
    }
    fn change(app: &mut App, handle: &Handle<Number>) {
        let mut numbers = app.world_mut().resource_mut::<Assets<Number>>();
        numbers.get_mut(handle).unwrap().0 += 1;
    }

    #[test]
    fn a_change_is_unclear_until_its_message_names_it() {
        let (mut app, handles) = app();
        assert_eq!(known(&app, &handles), (true, [false, false]));
        change(&mut app, &handles[0]);
        assert_eq!(known(&app, &handles), (false, [false, false]));
        app.update();
        assert_eq!(known(&app, &handles), (true, [true, false]));
        app.world_mut().resource_mut::<Changes<Number>>().forget();
        app.update();
        assert_eq!(known(&app, &handles), (true, [false, false]));
    }

    #[test]
    fn a_change_after_the_messages_stays_unclear_until_the_next_ones() {
        let (mut app, handles) = app();
        change(&mut app, &handles[0]);
        app.world_mut().resource_mut::<Late>().0 = Some(handles[1].clone());
        app.update();
        assert_eq!(known(&app, &handles), (false, [true, false]));
        app.update();
        assert_eq!(known(&app, &handles), (true, [true, true]));
    }

    #[test]
    fn only_as_many_changes_as_were_announced_are_our_own() {
        let (mut app, handles) = app();
        for (others, expected) in [(0, false), (1, true)] {
            change(&mut app, &handles[0]);
            let mut changes = app.world_mut().resource_mut::<Changes<Number>>();
            changes.is_own(handles[0].id());
            (0..others).for_each(|_| change(&mut app, &handles[0]));
            app.update();
            assert_eq!(known(&app, &handles), (true, [expected, false]));
        }
    }

    #[test]
    fn unused_assets_leave_no_doubt_about_the_others() {
        let (mut app, handles) = app();
        let mut numbers = app.world_mut().resource_mut::<Assets<Number>>();
        let other = numbers.add(Number(3));
        app.update();
        drop(other);
        app.add_systems(Update, |world: &mut World| {
            let tick = world.resource_ref::<Assets<Number>>().last_changed();
            assert_eq!(world.resource::<Assets<Number>>().len(), 2);
            assert!(world.resource::<Changes<Number>>().are_told(tick));
        });
        app.update();
        assert_eq!(known(&app, &handles), (true, [false, false]));
    }

    #[test]
    fn a_replaced_or_removed_asset_is_named() {
        let (mut app, handles) = app();
        let mut numbers = app.world_mut().resource_mut::<Assets<Number>>();
        numbers.insert(handles[0].id(), Number(9)).unwrap();
        numbers.remove(&handles[1]);
        app.update();
        assert_eq!(known(&app, &handles), (true, [true, true]));
    }
}
