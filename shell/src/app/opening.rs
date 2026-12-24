use std::path::Path;

use acord_viewport::Message;
use acord_viewport::editor::{OpenPlace, Opened};
use winit::event_loop::ActiveEventLoop;
use winit::window::WindowId;

use super::App;
use crate::Wake;
use crate::docked::{Over, Put};
use crate::prompt::{self, Ask, Prompt};

impl App {
    pub(super) fn front_id(&mut self) -> Option<WindowId> {
        self.front_editor().map(|editor| editor.window.id())
    }

    pub(super) fn open_from(&mut self, event_loop: &ActiveEventLoop, opened: Opened, id: Option<WindowId>, path: &Path) {
        if path.is_dir() {
            return self.open_workspace(event_loop, path, false);
        }
        match self.config.open_in(opened) {
            OpenPlace::Here => self.open_in(event_loop, id, path),
            OpenPlace::Window => self.spawn(event_loop, Some(path), false),
            OpenPlace::Pane => {
                if self.open_in_pane(event_loop, id, path) {
                    self.note_recent(path);
                }
            }
        }
    }

    /// falls back to a window when no pane has room
    pub(super) fn open_in_pane(&mut self, event_loop: &ActiveEventLoop, id: Option<WindowId>, path: &Path) -> bool {
        let Some(id) = id else {
            self.spawn(event_loop, Some(path), false);
            return true;
        };
        if !self.settle_pane(id) {
            return false;
        }
        let notes = self.notes_dir();
        self.show(id);
        let Some(editor) = self.editor(id) else { return false };
        match editor.dock(path, &notes) {
            Ok(true) => {
                self.start_pane(id);
                self.remember(path);
            }
            Ok(false) => self.spawn(event_loop, Some(path), false),
            Err(unread) => {
                let name = crate::files::display_name(path);
                self.notice(id, Ask::notice(&format!("Acord could not read {name}: {unread}."), None));
                return false;
            }
        }
        true
    }

    fn start_pane(&mut self, id: WindowId) {
        let Some(editor) = self.editors.iter_mut().find(|editor| editor.window.id() == id) else { return };
        editor.apply(&self.config);
        let proxy = self.proxy.clone();
        let Some(docked) = editor.viewport.docked() else { return };
        docked.state.start_compiler(self.compiler.clone(), move || {
            let _ = proxy.send_event(Wake::Compiled(id));
        });
        docked.state.update(Message::EvalAll);
    }

    pub(super) fn open_lib(&mut self, event_loop: &ActiveEventLoop) {
        let id = self.front_id();
        match crate::files::lib(&self.notes_dir()) {
            Ok(path) => self.open_from(event_loop, Opened::Lib, id, &path),
            Err(why) => {
                if let Some(id) = id {
                    self.notice(id, Ask::notice("lib.a could not be opened", Some(&why.to_string())));
                }
            }
        }
    }

    pub(super) fn settle_pane(&mut self, id: WindowId) -> bool {
        let notes = self.notes_dir();
        let Some(editor) = self.editor(id) else { return true };
        let put = editor.settle_docked(&notes);
        self.pane_put(id, put)
    }

    pub(super) fn save_pane(&mut self, id: WindowId, over: Over) -> bool {
        let notes = self.notes_dir();
        let Some(editor) = self.editor(id) else { return true };
        let put = editor.save_docked(over, &notes);
        self.pane_put(id, put)
    }

    fn pane_put(&mut self, id: WindowId, put: Put) -> bool {
        match put {
            Put::Written => {
                self.workspaces_changed();
                true
            }
            Put::Refused(why) => {
                self.refuse(id, &why);
                false
            }
            Put::Changed => {
                self.ask_about_pane(id);
                false
            }
        }
    }

    fn ask_about_pane(&mut self, id: WindowId) {
        if self.prompts.contains_key(&id) {
            return;
        }
        let Some(editor) = self.editor(id) else { return };
        let name = editor.docked_path().map(crate::files::display_name).unwrap_or_default();
        let ask = Ask {
            message: format!("{name} changed on disk while it was open."),
            detail: None,
            buttons: ["Keep Acord's", "Keep the disk's", "Cancel"].map(String::from).to_vec(),
        };
        prompt::show(editor, ask);
        self.prompts.insert(id, Prompt::Pane);
    }

    pub(super) fn answer_about_pane(&mut self, event_loop: &ActiveEventLoop, id: WindowId, choice: usize) {
        match choice {
            0 => {
                self.save_pane(id, Over::Anything);
            }
            1 => {
                let Some(path) = self.editor(id).and_then(|editor| editor.docked_path().map(Path::to_path_buf)) else { return };
                if let Some(editor) = self.editor(id) {
                    editor.undock();
                }
                self.open_in_pane(event_loop, Some(id), &path);
            }
            _ => {}
        }
    }

    pub(super) fn close_pane(&mut self, id: WindowId) {
        if self.settle_pane(id)
            && let Some(editor) = self.editor(id)
        {
            editor.undock();
        }
    }

    pub(super) fn save_unsaved(&mut self, id: WindowId) -> bool {
        let notes = self.notes_dir();
        let Some(editor) = self.editor(id) else { return true };
        if editor.document_unsaved(&notes) {
            let saved = editor.save(&notes);
            if !self.settle(id, saved) {
                return false;
            }
        }
        self.settle_pane(id)
    }

    /// writes the notes a closing window saves without asking, leaving out edits being discarded
    pub(super) fn save_what_saves_itself(&mut self, id: WindowId) -> bool {
        let notes = self.notes_dir();
        let Some(editor) = self.editor(id) else { return true };
        if !editor.document_unsaved(&notes) {
            let saved = editor.save_on_close(&notes);
            if !self.settle(id, saved) {
                return false;
            }
        }
        let discarded = self.editor(id).is_some_and(|editor| editor.docked_unsaved(&notes));
        discarded || self.settle_pane(id)
    }
}
