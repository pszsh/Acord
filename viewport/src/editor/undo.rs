use std::time::Instant;

use crate::text_widget::{self, Action, Cursor, Position};

use super::types::{EditKind, UndoSnapshot, COALESCE_MS, UNDO_MAX};

impl super::EditorState {
    pub(super) fn snapshot(&self) -> UndoSnapshot {
        let cursor = self.content().cursor();
        UndoSnapshot {
            text: self.get_clean_text(),
            cursor_line: cursor.position.line,
            cursor_col: cursor.position.column,
            free_placements: self.free_placements.clone(),
            frozen_doc_size: self.frozen_doc_size,
            file_layout: self.file_layout,
        }
    }

    pub fn has_edits(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn forget_history(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub(super) fn push_undo_snapshot(&mut self) {
        let snap = self.snapshot();
        self.undo_stack.push(snap);
        if self.undo_stack.len() > UNDO_MAX {
            self.undo_stack.remove(0);
        }
    }

    pub(super) fn maybe_snapshot(&mut self, kind: EditKind) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_edit_time).as_millis();
        let should_snap = kind != self.last_edit_kind
            || elapsed > COALESCE_MS
            || kind == EditKind::Enter
            || kind == EditKind::Paste;

        if should_snap {
            self.push_undo_snapshot();
        }

        self.last_edit_kind = kind;
        self.last_edit_time = now;
        self.redo_stack.clear();
    }

    pub(super) fn classify_edit(action: &text_widget::Action) -> Option<EditKind> {
        match action {
            Action::Edit(edit) => match edit {
                text_widget::Edit::Insert(_) => Some(EditKind::Insert),
                text_widget::Edit::Enter => Some(EditKind::Enter),
                text_widget::Edit::Backspace => Some(EditKind::Backspace),
                text_widget::Edit::Delete => Some(EditKind::Delete),
                text_widget::Edit::Paste(_) => Some(EditKind::Paste),
                _ => Some(EditKind::Other),
            },
            _ => None,
        }
    }

    pub(super) fn restore_snapshot(&mut self, snap: &UndoSnapshot) {
        if self.file_layout != snap.file_layout {
            self.file_layout = snap.file_layout;
            let ext = self.ext.clone();
            self.set_lang_from_ext(&ext);
        }
        self.replace_text_no_undo(&snap.text);
        self.run_eval();
        self.safe_move_to(Cursor {
            position: Position { line: snap.cursor_line, column: snap.cursor_col },
            selection: None,
        });
        self.free_placements = snap.free_placements.clone();
        self.frozen_doc_size = snap.frozen_doc_size;
    }

    pub(super) fn perform_undo(&mut self) {
        if self.undo_stack.is_empty() {
            return;
        }
        let current = self.snapshot();
        self.redo_stack.push(current);
        let snap = self.undo_stack.pop().unwrap();
        self.restore_snapshot(&snap);
        self.last_edit_kind = EditKind::Other;
    }

    pub(super) fn perform_redo(&mut self) {
        if self.redo_stack.is_empty() {
            return;
        }
        let current = self.snapshot();
        self.undo_stack.push(current);
        let snap = self.redo_stack.pop().unwrap();
        self.restore_snapshot(&snap);
        self.last_edit_kind = EditKind::Other;
    }
}
