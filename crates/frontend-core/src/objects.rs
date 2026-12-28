//! A subscribed object list. Keep the rows shared with workspace snapshots
//! and only invalidate a search when an ID or display name changes.
use pentimento_ipc::{ObjectCommand, SceneObject, UiToBevy};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NativeObjects {
    pub generation: Option<String>,
    pub rows: Arc<BTreeMap<String, SceneObject>>,
    pub selected: Arc<BTreeSet<String>>,
    pub names_revision: u64,
}

impl NativeObjects {
    pub(crate) fn update(
        &mut self,
        generation: &str,
        reset: bool,
        updated: &[SceneObject],
        removed: &[String],
        selected: Option<&[String]>,
    ) {
        if reset {
            self.rows = Default::default();
            self.selected = Default::default();
            self.generation = Some(generation.to_owned());
        } else if self.generation.as_deref() != Some(generation) {
            // A late patch cannot populate a different list.
            return;
        }
        let mut renamed = reset;
        if !removed.is_empty() || !updated.is_empty() {
            let rows = Arc::make_mut(&mut self.rows);
            for id in removed {
                renamed |= rows.remove(id).is_some();
            }
            for row in updated {
                renamed |= rows
                    .get(&row.id)
                    .is_none_or(|before| before.name != row.name);
                rows.insert(row.id.clone(), row.clone());
            }
        }
        if renamed {
            self.names_revision = self.names_revision.wrapping_add(1);
        }
        if let Some(selected) = selected {
            self.selected = Arc::new(selected.iter().cloned().collect());
        }
    }

    pub fn single(&self) -> Option<&SceneObject> {
        if self.selected.len() != 1 {
            return None;
        }
        self.rows.get(self.selected.first()?)
    }

    pub fn edit(&self, command: ObjectCommand) -> Option<UiToBevy> {
        Some(UiToBevy::EditObjects {
            expected_generation: self.generation.clone()?,
            command,
        })
    }

    pub fn select(&self, id: &str, extend: bool) -> ObjectCommand {
        if extend && self.selected.contains(id) {
            return ObjectCommand::Deselect {
                ids: vec![id.to_owned()],
            };
        }
        let mut ids = if extend {
            self.selected.iter().cloned().collect()
        } else {
            Vec::new()
        };
        ids.push(id.to_owned());
        ObjectCommand::Select { ids }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_and_transform_patches_reuse_the_search_and_ignore_stale_generations() {
        let mut listed = NativeObjects::default();
        let mut row = SceneObject {
            id: "a".into(),
            name: "A".into(),
            material_id: None,
            visible: true,
            transform: Default::default(),
        };
        listed.update("4", true, &[row.clone()], &[], None);
        let earlier = listed.clone();
        listed.update("4", false, &[], &[], Some(&["a".into()]));
        assert!(Arc::ptr_eq(&listed.rows, &earlier.rows));
        row.transform.position[1] = 3.;
        listed.update("4", false, &[row.clone()], &[], None);
        assert_eq!(listed.single(), Some(&row));
        assert_eq!(earlier.rows["a"].transform.position[1], 0.);
        assert_eq!(earlier.names_revision, listed.names_revision);
        row.name = "B".into();
        listed.update("4", false, &[row.clone()], &[], None);
        assert_ne!(earlier.names_revision, listed.names_revision);
        listed.update("5", true, &[], &[], None);
        listed.update("4", false, &[row], &[], Some(&["a".into()]));
        assert!(listed.rows.is_empty() && listed.selected.is_empty());
    }
}
