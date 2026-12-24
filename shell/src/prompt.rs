use winit::window::WindowId;

use crate::editor::Editor;

#[derive(Debug, Clone)]
pub enum Prompt {
    Unsaved { shown: WindowId, unsaved: Vec<WindowId> },
    Discard(WindowId),
    Pane,
    Notice,
}

pub struct Ask {
    pub message: String,
    pub detail: Option<String>,
    pub buttons: Vec<String>,
}

impl Ask {
    pub fn notice(message: &str, detail: Option<&str>) -> Ask {
        Ask { message: message.to_string(), detail: detail.map(str::to_string), buttons: vec!["OK".to_string()] }
    }
}

#[cfg(target_os = "macos")]
pub fn show(editor: &mut Editor, ask: Ask) {
    crate::macos::alert::sheet(&editor.window, &ask);
}

#[cfg(not(target_os = "macos"))]
pub fn show(editor: &mut Editor, ask: Ask) {
    editor.viewport.edit().set_ask(Some(acord_viewport::editor::Ask {
        message: ask.message,
        detail: ask.detail,
        buttons: ask.buttons,
    }));
    editor.window.focus_window();
}
