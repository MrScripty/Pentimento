//! Drags in the scene that belong to a tool of the page instead of objects and handles.
use super::RenderPage;
use crate::picking::clicks::SceneClick;
use crate::{EditModeState, FrontendInputBlockState, FrontendScenePointerInput};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowEvent};
use pentimento_ipc::EditMode;

/// One step of a drag, in logical pixels of the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Step {
    Began(Vec2),
    Moved { from: Vec2, to: Vec2 },
    Ended { from: Vec2, to: Vec2 },
    GivenUp,
}

/// What the pointer did in this frame while a tool takes drags.
#[derive(Resource, Default)]
pub(super) struct Drag {
    pub steps: Vec<Step>,
    from: Option<Vec2>,
    cursor: Option<Vec2>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn read(
    mut raw: MessageReader<WindowEvent>,
    admitted: Option<Res<FrontendScenePointerInput>>,
    blocks: Option<Res<FrontendInputBlockState>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    mode: Res<EditModeState>,
    page: Res<RenderPage>,
    mut clicks: ResMut<Messages<SceneClick>>,
    mut drag: ResMut<Drag>,
) {
    let Drag {
        steps,
        from,
        cursor,
    } = &mut *drag;
    steps.clear();
    let of_page = mode.mode == EditMode::Render && page.takes_drags();
    let Some((id, window)) = windows.single().ok().filter(|_| of_page) else {
        raw.clear();
        if from.take().is_some() {
            steps.push(Step::GivenUp);
        }
        return;
    };
    clicks.clear();
    let escaped = keys.is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
    if escaped && from.take().is_some() {
        steps.push(Step::GivenUp);
    }
    let events: Vec<WindowEvent> = match admitted.as_deref() {
        Some(frame) => {
            raw.clear();
            frame.events(id).unwrap_or_default().to_vec()
        }
        None if from.is_none() && blocks.is_some_and(|b| b.blocks_pointer()) => {
            raw.clear();
            return;
        }
        None => raw.read().cloned().collect(),
    };
    if cursor.is_none() {
        *cursor = window.cursor_position();
    }
    for event in events {
        match event {
            WindowEvent::CursorMoved(moved) if moved.window == id => {
                *cursor = Some(moved.position);
                if let Some(from) = *from {
                    let to = moved.position;
                    steps.push(Step::Moved { from, to });
                }
            }
            WindowEvent::MouseButtonInput(button)
                if button.window == id && button.button == MouseButton::Left =>
            {
                if button.state.is_pressed() {
                    *from = cursor.or(window.cursor_position());
                    steps.extend(from.map(Step::Began));
                } else if let (Some(from), Some(to)) = (from.take(), *cursor) {
                    steps.push(Step::Ended { from, to });
                }
            }
            _ => {}
        }
    }
}
