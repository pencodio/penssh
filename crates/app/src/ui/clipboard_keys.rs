// Design screens: none of its own (keys of every window with a text box).

//! The clipboard keys of every window (docs/spec.md, Milestone 13, "Core API for the UI").
//! egui-winit's clipboard shortcuts turn Ctrl+V into a paste event only when the Windows
//! clipboard holds text or an image, and into nothing at all otherwise, so Ctrl+V could never
//! paste files copied in Explorer. PenSSH turns those shortcuts off (`main.rs`) and makes the
//! events itself at the start of each window's frame, as egui-winit did: Ctrl+X and Ctrl+C
//! (Shift+Delete, Ctrl+Insert) become cut and copy, Ctrl+V (Shift+Insert) becomes a paste of the
//! clipboard's text for the text boxes, and stays a key when there is no text, so the file lists
//! can paste whatever the clipboard holds (`clipboard_command` tells them it is a paste).

use eframe::egui::{self, Event, Key};

/// Makes the cut, copy and paste events of this frame's clipboard keys.
///
/// @param ctx the context of the window, at the start of its frame.
/// @param read_text reads the Windows clipboard's text; called only for a paste key.
pub fn restore(ctx: &egui::Context, read_text: impl FnMut() -> Option<String>) {
    let has_keys = ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| clipboard_command(event).is_some())
    });
    if has_keys {
        ctx.input_mut(|input| translate(&mut input.events, read_text));
    }
}

/// What a clipboard key does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Cut,
    Copy,
    Paste,
}

/// Tells which clipboard command a key press is, by egui-winit's rules.
///
/// @param event an input event.
/// @return the command, or None for any other event.
pub fn clipboard_command(event: &Event) -> Option<Command> {
    let Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    let command_only = modifiers.command_only();
    match key {
        Key::Cut => Some(Command::Cut),
        Key::Copy => Some(Command::Copy),
        Key::Paste => Some(Command::Paste),
        Key::X if command_only => Some(Command::Cut),
        Key::C if command_only => Some(Command::Copy),
        Key::V if command_only => Some(Command::Paste),
        Key::Delete if modifiers.shift => Some(Command::Cut),
        Key::Insert if modifiers.ctrl => Some(Command::Copy),
        Key::Insert if modifiers.shift => Some(Command::Paste),
        _ => None,
    }
}

/// Replaces the clipboard keys with cut, copy and paste events. A paste key with no text on
/// the clipboard stays a key.
///
/// @param events the frame's events.
/// @param read_text reads the clipboard's text.
fn translate(events: &mut [Event], mut read_text: impl FnMut() -> Option<String>) {
    for event in events.iter_mut() {
        let replacement = match clipboard_command(event) {
            None => continue,
            Some(Command::Cut) => Event::Cut,
            Some(Command::Copy) => Event::Copy,
            Some(Command::Paste) => {
                let text = read_text()
                    .map(|text| text.replace("\r\n", "\n"))
                    .filter(|text| !text.is_empty());
                match text {
                    Some(text) => Event::Paste(text),
                    None => continue,
                }
            }
        };
        *event = replacement;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Modifiers;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn ctrl_x_and_ctrl_c_become_cut_and_copy() {
        let mut events = vec![
            key(Key::X, Modifiers::COMMAND),
            key(Key::C, Modifiers::COMMAND),
            key(Key::Delete, Modifiers::SHIFT),
            key(Key::A, Modifiers::COMMAND),
        ];
        translate(&mut events, || panic!("no paste key"));
        assert_eq!(events[0], Event::Cut);
        assert_eq!(events[1], Event::Copy);
        assert_eq!(events[2], Event::Cut);
        assert_eq!(events[3], key(Key::A, Modifiers::COMMAND));
    }

    #[test]
    fn ctrl_v_pastes_text_and_stays_a_key_without_text() {
        let mut events = vec![key(Key::V, Modifiers::COMMAND)];
        translate(&mut events, || Some("a\r\nb".to_owned()));
        assert_eq!(events, vec![Event::Paste("a\nb".to_owned())]);
        // Files from Explorer, an image or nothing: no text.
        let mut events = vec![key(Key::V, Modifiers::COMMAND)];
        translate(&mut events, || None);
        assert_eq!(events, vec![key(Key::V, Modifiers::COMMAND)]);
        // Ctrl+Shift+V is not a paste.
        let shifted = Modifiers::COMMAND | Modifiers::SHIFT;
        let mut events = vec![key(Key::V, shifted)];
        translate(&mut events, || panic!("not a paste"));
        assert_eq!(events, vec![key(Key::V, shifted)]);
    }
}
