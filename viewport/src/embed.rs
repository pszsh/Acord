//! helpers for embedding EditorState inside an external iced application.
//!
//! the editor produces a fully-functional iced widget via EditorState::view().
//! callers also need to drive periodic state work (eval debounce, autosave hints)
//! by calling EditorState::tick() once per frame, and drain pending clipboard or
//! shell-action output. these helpers wrap the common patterns.
//!
//! example:
//!
//! ```ignore
//! use acord_viewport::{EditorState, embed};
//!
//! struct App { editor: EditorState }
//!
//! enum Msg { Acord(acord_viewport::Message), Tick }
//!
//! fn update(&mut self, msg: Msg) {
//!     match msg {
//!         Msg::Acord(m) => self.editor.update(m),
//!         Msg::Tick => {
//!             self.editor.tick();
//!             let pending = self.editor.drain_pending();
//!             if let Some(text) = pending.clipboard {
//!                 // copy to host clipboard
//!             }
//!         }
//!     }
//! }
//!
//! fn view(&self) -> Element<'_, Msg> {
//!     self.editor.view().map(Msg::Acord)
//! }
//!
//! fn subscription(&self) -> Subscription<Msg> {
//!     iced::time::every(embed::TICK_INTERVAL).map(|_| Msg::Tick)
//! }
//! ```

use std::time::Duration;

use crate::editor::EditorState;

/// recommended tick interval for embedded use (60 fps cadence).
pub const TICK_INTERVAL: Duration = Duration::from_millis(16);

/// snapshot of host-handled state the editor produced this frame.
pub struct Pending {
    /// text the editor wants written to the host clipboard, if any.
    pub clipboard: Option<String>,
    /// numeric command the host shell should act on, if any.
    pub shell_action: Option<crate::editor::ShellAction>,
    /// widget that should receive iced focus this frame, if any.
    pub focus: Option<iced_wgpu::core::widget::Id>,
}

impl EditorState {
    /// pulls every host-handled output for this frame and clears it from the editor.
    pub fn drain_pending(&mut self) -> Pending {
        Pending {
            clipboard: self.pending_clipboard.take(),
            shell_action: self.take_pending_shell_action(),
            focus: self.take_pending_focus(),
        }
    }

    /// records the surface size so the minimap, scrollable math, and free-layer
    /// placement can size themselves correctly.
    pub fn set_viewport_size(&mut self, width: f32, height: f32) {
        self.viewport_size = (width, height);
    }
}
