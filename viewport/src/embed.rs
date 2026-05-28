//! embedding helpers for EditorState inside an external iced application.

use std::time::Duration;

use crate::editor::EditorState;

/// tick cadence for embedded use.
pub const TICK_INTERVAL: Duration = Duration::from_millis(16);

/// host-handled output produced during the current frame.
pub struct Pending {
    pub clipboard: Option<String>,
    pub shell_action: Option<crate::editor::ShellAction>,
    pub focus: Option<iced_wgpu::core::widget::Id>,
}

impl EditorState {
    /// pulls clipboard, shell-action, and focus output and clears it.
    pub fn drain_pending(&mut self) -> Pending {
        Pending {
            clipboard: self.pending_clipboard.take(),
            shell_action: self.take_pending_shell_action(),
            focus: self.take_pending_focus(),
        }
    }

    /// records the current surface size.
    pub fn set_viewport_size(&mut self, width: f32, height: f32) {
        self.viewport_size = (width, height);
    }
}
