//! Forward keys with the modifiers held at each event. The stock bridge uses
//! the last modifiers of the frame, losing shortcuts pressed and released
//! between frames and sometimes typing their letters into an active field.

use super::keyboard::{advance_modifiers, after_focus_loss, keyboard_state_before_batch};
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use bevy::window::{PrimaryWindow, WindowEvent};
use bevy_egui::egui::{Event, Key as EguiKey};
use bevy_egui::helpers::{bevy_to_egui_key, bevy_to_egui_physical_key};
use bevy_egui::input::{EguiInputEvent, ModifierKeysState};
use bevy_egui::{EguiClipboard, EguiContextSettings, PrimaryEguiContext};
use pentimento_ipc::Modifiers;

pub(crate) fn send(
    mut input: MessageReader<WindowEvent>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    contexts: Query<(Entity, &EguiContextSettings), With<PrimaryEguiContext>>,
    final_keys: Res<ButtonInput<KeyCode>>,
    mut alt_graph: Local<ButtonInput<KeyCode>>,
    mut clipboard: ResMut<EguiClipboard>,
    mut output: MessageWriter<EguiInputEvent>,
) {
    // The native editor has one window and a single primary egui overlay.
    // Its ordered stream retains the position of focus changes among keys.
    let batch: Vec<_> = input.read().collect();
    let (Ok((id, window)), Ok((context, settings))) = (windows.single(), contexts.single()) else {
        alt_graph.reset_all();
        return;
    };
    if !window.focused
        || !settings
            .input_system_settings
            .run_write_keyboard_input_messages_system
    {
        alt_graph.reset_all();
        return;
    }
    let resume = after_focus_loss(&batch, id);
    let keys = batch[resume.unwrap_or(0)..]
        .iter()
        .filter_map(|event| match event {
            WindowEvent::KeyboardInput(key) if key.window == id => Some(key),
            _ => None,
        });
    let mut pressed = if resume.is_some() {
        alt_graph.reset_all();
        ButtonInput::default()
    } else {
        keyboard_state_before_batch(keys.clone(), &final_keys)
    };
    for message in keys {
        let held = advance_modifiers(message, &mut pressed, &mut alt_graph);
        events(
            message,
            held,
            || clipboard.get_text(),
            |event| {
                output.write(EguiInputEvent { context, event });
            },
        );
    }
}

fn events(
    input: &KeyboardInput,
    held: Modifiers,
    paste: impl FnOnce() -> Option<String>,
    mut send: impl FnMut(Event),
) {
    let mut keys = ModifierKeysState::default();
    keys.win = held.meta;
    keys.ctrl = held.ctrl && !held.alt_graph;
    keys.alt = held.alt && !held.alt_graph;
    keys.shift = held.shift;
    let pressed = input.state.is_pressed();
    if pressed && keys.text_input_is_allowed() {
        let text = match &input.logical_key {
            Key::Character(value) => Some(value.as_str()),
            Key::Space => Some(" "),
            _ => None,
        };
        if let Some(text) = text.filter(|text| !text.chars().any(char::is_control)) {
            send(Event::Text(text.into()));
        }
    }
    let physical_key = bevy_to_egui_physical_key(&input.key_code);
    let Some(key) = bevy_to_egui_key(&input.logical_key).or(physical_key) else {
        return;
    };
    let modifiers = keys.to_egui_modifiers();
    send(Event::Key {
        key,
        physical_key,
        pressed,
        modifiers,
        repeat: input.repeat,
    });
    if pressed && modifiers.command && !modifiers.alt {
        match key {
            EguiKey::C => send(Event::Copy),
            EguiKey::X => send(Event::Cut),
            EguiKey::V => {
                if let Some(text) = paste() {
                    send(Event::Paste(text));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::input::ButtonState::{Pressed, Released};

    fn key(key_code: KeyCode, logical_key: Key) -> KeyboardInput {
        KeyboardInput {
            key_code,
            logical_key,
            state: Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        }
    }

    fn chord(keys: &[KeyboardInput]) -> Vec<Event> {
        let mut batch = keys.to_vec();
        batch.extend(keys.iter().rev().cloned().map(|mut key| {
            key.state = Released;
            key
        }));
        let mut state = keyboard_state_before_batch(batch.iter(), &ButtonInput::default());
        let mut alt_graph = ButtonInput::default();
        let mut sent = Vec::new();
        for message in batch {
            let held = advance_modifiers(&message, &mut state, &mut alt_graph);
            events(
                &message,
                held,
                || Some("Ébauche".into()),
                |event| sent.push(event),
            );
        }
        sent
    }

    fn command() -> KeyboardInput {
        if cfg!(target_os = "macos") {
            key(KeyCode::SuperLeft, Key::Super)
        } else {
            key(KeyCode::ControlLeft, Key::Control)
        }
    }

    #[test]
    fn only_the_refocused_editor_receives_the_new_save_chord() {
        use bevy::window::WindowFocused;
        let mut app = App::new();
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<EguiClipboard>()
            .add_message::<WindowEvent>()
            .add_message::<EguiInputEvent>()
            .add_systems(Update, send);
        let id = app
            .world_mut()
            .spawn((
                Window {
                    focused: true,
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        let context = app.world_mut().spawn(PrimaryEguiContext).id();
        let focus = |focused| {
            WindowEvent::WindowFocused(WindowFocused {
                window: id,
                focused,
            })
        };
        let event = |mut key: KeyboardInput| {
            key.window = id;
            WindowEvent::KeyboardInput(key)
        };
        app.world_mut().write_message_batch([
            event(key(KeyCode::ShiftLeft, Key::Shift)),
            focus(false),
            event(key(KeyCode::KeyX, Key::Character("x".into()))),
            focus(true),
            event(command()),
            event(key(KeyCode::KeyS, Key::Character("s".into()))),
        ]);
        app.update();
        let events = app
            .world_mut()
            .resource_mut::<Messages<EguiInputEvent>>()
            .drain()
            .collect::<Vec<_>>();
        let [saved] = &events[..] else {
            panic!("unexpected {} egui events", events.len())
        };
        assert_eq!(saved.context, context);
        assert!(
            matches!(&saved.event, Event::Key {key:EguiKey::S, pressed:true, modifiers,..} if modifiers.command && !modifiers.shift)
        );
    }

    #[test]
    fn a_complete_save_as_chord_between_frames_has_its_modifiers_and_types_no_s() {
        let sent = chord(&[
            command(),
            key(KeyCode::ShiftLeft, Key::Shift),
            key(KeyCode::KeyS, Key::Character("S".into())),
        ]);
        assert!(!sent.iter().any(|event| matches!(event, Event::Text(_))));
        assert_eq!(
            sent.iter()
                .filter(|event| matches!(event, Event::Key {
            key: EguiKey::S, pressed: true, modifiers, ..
        } if modifiers.command && modifiers.shift))
                .count(),
            1
        );
    }

    #[test]
    fn a_paste_reads_the_clipboard_once_and_alt_graph_types_text() {
        let paste = chord(&[command(), key(KeyCode::KeyV, Key::Character("v".into()))]);
        let content: Vec<_> = paste
            .iter()
            .filter_map(|event| match event {
                Event::Paste(text) | Event::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(content, ["Ébauche"]);
        let typed = chord(&[
            key(KeyCode::ControlLeft, Key::Control),
            key(KeyCode::AltRight, Key::AltGraph),
            key(KeyCode::KeyV, Key::Character("@".into())),
        ]);
        assert!(
            typed
                .iter()
                .any(|event| matches!(event, Event::Text(text) if text == "@"))
        );
        assert!(!typed.iter().any(|event| matches!(event, Event::Paste(_))));
    }
}
