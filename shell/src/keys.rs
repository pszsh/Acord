use winit::keyboard::{Key, ModifiersState};

use crate::Action;

pub fn shortcut(modifiers: ModifiersState, key: &Key) -> Option<Action> {
    let Key::Character(typed) = key else { return None };
    let typed = typed.chars().next()?.to_ascii_lowercase();
    if modifiers.alt_key() && !modifiers.control_key() && typed == 'b' {
        return Some(Action::ToggleBrowser);
    }
    if !modifiers.control_key() || modifiers.alt_key() {
        return None;
    }
    match (modifiers.shift_key(), typed) {
        (false, 'n') => Some(Action::NewWindow),
        (true, 'n') => Some(Action::NewNote),
        (false, 'o') => Some(Action::Open),
        (true, 'o') => Some(Action::OpenFolder),
        (false, 's') => Some(Action::Save),
        (true, 's') => Some(Action::SaveAs),
        (false, 'p') => Some(Action::Print),
        (false, 'q') => Some(Action::Quit),
        (false, ',') => Some(Action::Settings),
        (false, '=' | '+') => Some(Action::ZoomIn),
        (false, '-') => Some(Action::ZoomOut),
        (true, '0' | ')') => Some(Action::ZoomReset),
        _ => None,
    }
}
