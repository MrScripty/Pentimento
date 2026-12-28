//! Invalidate cached observations by stable identity, without serializing meshes
//! or scanning pixel buffers to compare two revisions.
use super::{LookDocument, Outcome, ProjectDocument};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Completion information for Rust clients that keep an incremental mirror.
#[derive(Debug)]
pub struct Execution {
    pub outcome: Outcome,
    pub changes: Option<Changes>,
}

/// IDs local to one project. An updated record was rewritten and its cached
/// properties should be queried again, even if it still looks the same.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, JsonSchema)]
pub struct ChangedIds<Id> {
    pub added: Vec<Id>,
    pub updated: Vec<Id>,
    pub removed: Vec<Id>,
}

/// Proposed changes for a dry run, actual changes for a committed revision.
/// On replacement, drop every old ID and take the returned scene as a new base.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, JsonSchema)]
pub struct Changes {
    pub project_replaced: bool,
    pub objects: ChangedIds<String>,
    pub lights: ChangedIds<u32>,
    /// Camera orbit and target.
    pub camera: bool,
    /// Lights, surroundings, sky, medium, exposure or render settings.
    pub look: bool,
    /// The active canvas, projection mode or target changed.
    pub projection: bool,
}

fn compare<Key: Ord + Copy, Value: PartialEq, Id: Default>(
    before: impl Iterator<Item = (Key, Value)>,
    after: impl Iterator<Item = (Key, Value)>,
    convert: impl Fn(Key) -> Id,
) -> ChangedIds<Id> {
    let mut old: BTreeMap<_, _> = before.collect();
    let mut changes = ChangedIds::default();
    for (key, value) in after {
        match old.remove(&key) {
            None => changes.added.push(convert(key)),
            Some(previous) if previous != value => changes.updated.push(convert(key)),
            Some(_) => {}
        }
    }
    changes.removed.extend(old.into_keys().map(convert));
    changes
}

impl Changes {
    pub(super) fn between(old: &ProjectDocument, new: &ProjectDocument) -> Self {
        fn objects(doc: &ProjectDocument) -> impl Iterator<Item = (u64, impl PartialEq)> + '_ {
            doc.objects.iter().map(|o| (o.id, Arc::as_ptr(o)))
        }
        Self {
            project_replaced: false,
            objects: compare(objects(old), objects(new), |key| key.to_string()),
            lights: compare(
                old.look.iter().flat_map(LookDocument::light_states),
                new.look.iter().flat_map(LookDocument::light_states),
                |key| key,
            ),
            camera: old.view != new.view,
            look: old.lighting != new.lighting
                || old.ambient_occlusion != new.ambient_occlusion
                || old.look != new.look,
            projection: old.active_canvas != new.active_canvas
                || old.live_projection != new.live_projection
                || old.uv_receiver != new.uv_receiver,
        }
    }
}
