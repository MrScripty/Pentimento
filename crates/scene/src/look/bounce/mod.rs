//! Preview one diffuse bounce. The project holds settings only, so the grid can
//! be rebuilt on a different device or derived again after an undo.
use bevy::prelude::*;
use pentimento_ipc::{BounceSettings, BounceStatus};

pub(super) use volume::Volume;
#[cfg_attr(target_arch = "wasm32", path = "web.rs")]
mod live;
mod volume;
mod watch;
pub(super) use live::BouncePlugin;

pub(super) fn status(world: &World, settings: BounceSettings) -> BounceStatus {
    if !settings.enabled {
        return BounceStatus::Off;
    }
    if let Some(state) = world.get_resource::<live::Preview>() {
        #[cfg(target_arch = "wasm32")]
        if state.status() == BounceStatus::Ready {
            use super::light_pattern::packed;
            if packed::failed(world) {
                return BounceStatus::Failed;
            }
            if !packed::ready_for_picture(world) {
                return BounceStatus::Baking;
            }
        }
        return state.status();
    }
    BounceStatus::Unavailable
}
