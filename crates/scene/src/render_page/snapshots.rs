//! Pictures of the traced view that were kept, to compare them and to return to their
//! light. They belong to the session, not to the project.
use super::{RenderPage, show};
use crate::look::arrangement::Arrangement;
use bevy::prelude::*;
use pentimento_ipc::{Comparison, SnapshotInfo, TracePhase};

/// Each one takes as much memory of the graphics card as a window.
const MOST: usize = 16;
const LONGEST_NAME: usize = 80;

pub(super) struct Kept {
    pub info: SnapshotInfo,
    pub image: Handle<Image>,
    place: [f32; 4],
    look: Arrangement,
}

fn position(page: &RenderPage, id: u32) -> Result<usize, String> {
    let found = page.snapshots.iter().position(|s| s.info.id == id);
    found.ok_or("This snapshot is no longer there.".into())
}

pub(super) fn take(world: &mut World) -> Result<(), String> {
    let page = world.resource::<RenderPage>();
    if page.snapshots.len() >= MOST {
        return Err(format!(
            "There are {MOST} snapshots already. Remove one of them first."
        ));
    }
    if page.mixer.is_some() {
        return Err("Apply or close the Light Mixer first, so that the lights fit.".into());
    }
    // While the picture catches up with the scene, it does not show the present light.
    let settled = !page.stale.objects
        && !page.stale.looks
        && !page.stale.light
        && matches!(
            page.progress.phase,
            TracePhase::Tracing | TracePhase::Paused | TracePhase::Done
        );
    let (samples, size) = (page.progress.samples, page.progress.size);
    let (image, place) = settled
        .then(|| show::keep(world))
        .flatten()
        .ok_or("Wait for the traced picture before you keep it.")?;
    let look = Arrangement::of(world);
    let mut page = world.resource_mut::<RenderPage>();
    page.last_snapshot += 1;
    let id = page.last_snapshot;
    page.snapshots.push(Kept {
        info: SnapshotInfo {
            id,
            name: format!("Snapshot {id}"),
            size,
            samples,
        },
        image,
        place,
        look,
    });
    Ok(())
}

pub(super) fn rename(page: &mut RenderPage, id: u32, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.len() > LONGEST_NAME {
        return Err("Enter a shorter name that is not empty.".into());
    }
    let at = position(page, id)?;
    name.clone_into(&mut page.snapshots[at].info.name);
    Ok(())
}

pub(super) fn remove(page: &mut RenderPage, id: u32) -> Result<(), String> {
    let at = position(page, id)?;
    page.snapshots.remove(at);
    if page.comparison.is_some_and(|c| c.snapshot == id) {
        page.comparison = None;
    }
    Ok(())
}

pub(super) fn restore(world: &mut World, id: u32) -> Result<(), String> {
    let page = world.resource::<RenderPage>();
    let look = page.snapshots[position(page, id)?].look.clone();
    look.bring_back(world);
    Ok(())
}

pub(super) fn compare(page: &mut RenderPage, with: Option<Comparison>) -> Result<(), String> {
    if let Some(with) = with {
        position(page, with.snapshot)?;
        if !(0.0..=1.0).contains(&with.divider) {
            return Err("The divider belongs inside the window.".into());
        }
    }
    page.comparison = with;
    Ok(())
}

/// Show the comparison that is chosen beside the traced picture.
pub(super) fn show(world: &mut World, page: &RenderPage) {
    let shared = page.comparison.and_then(|with| {
        let kept = page.snapshots.iter().find(|s| s.info.id == with.snapshot)?;
        Some((&kept.image, kept.place, with.divider))
    });
    show::compare(world, shared);
}

/// Another project has other lights.
pub(crate) fn forget(world: &mut World) {
    if let Some(mut page) = world.get_resource_mut::<RenderPage>() {
        page.snapshots.clear();
        (page.comparison, page.solo) = (None, None);
        super::mixer::close(&mut page);
    }
}
