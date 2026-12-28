//! Apply only recognized library shader changes before Bevy extracts assets.
//! Each renderer declares its own changes and handles missing support.
use bevy::prelude::*;
use bevy::shader::{Shader, Source};

/// A file of the engine, and what is replaced in it. Each text is there exactly once.
pub(in crate::look) struct Change {
    pub file: &'static str,
    pub texts: &'static [(&'static str, &'static str)],
    /// What is added at the end.
    pub more: fn() -> String,
}

/// The shader with the changes, or none if it is not what this was written for.
fn changed(change: &Change, source: &str) -> Option<String> {
    let mut source = source.to_owned();
    for (old, new) in change.texts {
        if source.matches(old).count() != 1 {
            return None;
        }
        source = source.replace(old, new);
    }
    Some(source + &(change.more)())
}

/// Make changes to the shaders that arrived. `missing` is what does not work without.
pub(in crate::look) fn apply(
    changes: &[Change],
    arrived: &mut MessageReader<AssetEvent<Shader>>,
    shaders: &mut Assets<Shader>,
    ready: &mut [bool],
    missing: &str,
) {
    for event in arrived.read() {
        let AssetEvent::Added { id } = event else {
            continue;
        };
        let Some(shader) = shaders.get(*id) else {
            continue;
        };
        let known = changes.iter().position(|c| shader.path.ends_with(c.file));
        let (Some(index), Source::Wesl(source)) = (known, &shader.source) else {
            continue;
        };
        let Some(source) = changed(&changes[index], source) else {
            error!("{missing}: {} is unknown", shader.path);
            continue;
        };
        let shader = Shader::from_wesl(source, shader.path.clone());
        // The renderer has not heard of this shader yet, so there is no change to tell.
        if let Some(now) = shaders.get_mut_untracked(*id) {
            *now = shader;
            ready[index] = true;
        }
    }
}
