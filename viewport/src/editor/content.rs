use std::time::Instant;

use iced_wgpu::core::widget::Id as WidgetId;

use crate::blocks::{self, BoxedBlock};
use crate::table_block::{self, TableBlock};
use crate::text_block::TextBlock;
use crate::text_widget::{self, Action, Cursor, Motion, Position};

use super::{block_editor_id, splice_first_empty_slot};

impl super::EditorState {
    /// updates the focused block index and mirrors it into the selection state
    pub(super) fn set_focused_block(&mut self, idx: usize) {
        self.focused_block = idx;
        self.editing = None;
        for block in self.registry.values_mut() {
            if let Some(tb) = block.as_any_mut().downcast_mut::<TableBlock>() {
                tb.table_selected = false;
            }
        }
        if let Some(block) = self.block_at(idx) {
            let path = crate::selection::NodePath::block(block.id());
            self.selection = crate::selection::Selection::Caret(path.clone());
            self.focus = Some(path);
        }
    }

    /// marks a cell as selected without entering edit mode
    pub(super) fn set_selected_cell(&mut self, idx: usize, row: usize, col: usize) {
        self.focused_block = idx;
        self.editing = None;
        if let Some(block) = self.block_at(idx) {
            let path = crate::selection::NodePath::cell(block.id(), row, col);
            self.selection = crate::selection::Selection::Caret(path.clone());
            self.focus = Some(path);
        }
    }

    /// marks a cell as in edit mode and gives it iced focus
    pub(super) fn set_editing_cell(&mut self, idx: usize, row: usize, col: usize) {
        self.focused_block = idx;
        let bid = self.block_at(idx).map(|b| b.id());
        if let Some(bid) = bid {
            let path = crate::selection::NodePath::cell(bid, row, col);
            self.editing = Some(path.clone());
            self.selection = crate::selection::Selection::Caret(path.clone());
            self.focus = Some(path);
            self.pending_focus = Some(table_block::cell_id(bid, row, col));
        }
    }

    /// escapes the table upward into the previous text block
    pub(super) fn escape_table_up(&mut self, table_idx: usize) {
        if table_idx > 0 {
            if let Some(tb) = self.text_block_at(table_idx - 1) {
                let block_id = tb.id;
                let last_line = tb.content.line_count().saturating_sub(1);
                let last_col = tb
                    .content
                    .line(last_line)
                    .map(|l| l.text.len())
                    .unwrap_or(0);
                self.set_focused_block(table_idx - 1);
                self.pending_focus = Some(block_editor_id(block_id));
                self.safe_move_to(Cursor {
                    position: Position { line: last_line, column: last_col },
                    selection: None,
                });
                return;
            }
        }
        self.push_undo_snapshot();
        let lang = self.lang_str();
        let new_id = blocks::next_id();
        let new_block: BoxedBlock = Box::new(TextBlock::new(new_id, "", 0, lang));
        let insert_at = table_idx.min(self.block_count());
        self.insert_block(insert_at, new_block);
        self.recount_block_lines();
        self.set_focused_block(insert_at);
        self.pending_focus = Some(block_editor_id(new_id));
        self.reparse();
    }

    /// escapes the table downward into the next text block
    pub(super) fn escape_table_down(&mut self, table_idx: usize) {
        let next_idx = table_idx + 1;
        if next_idx < self.block_count() {
            if let Some(tb) = self.text_block_at(next_idx) {
                let block_id = tb.id;
                self.set_focused_block(next_idx);
                self.pending_focus = Some(block_editor_id(block_id));
                self.safe_move_to(Cursor {
                    position: Position { line: 0, column: 0 },
                    selection: None,
                });
                return;
            }
        }
        self.push_undo_snapshot();
        let lang = self.lang_str();
        let new_id = blocks::next_id();
        let new_block: BoxedBlock = Box::new(TextBlock::new(new_id, "", 0, lang));
        let insert_at = next_idx.min(self.block_count());
        self.insert_block(insert_at, new_block);
        self.recount_block_lines();
        self.set_focused_block(insert_at);
        self.pending_focus = Some(block_editor_id(new_id));
        self.reparse();
    }

    /// fills the first empty [] slot in the editing cell's formula with the clicked cell's address.
    pub(super) fn try_fill_formula_slot(
        &mut self,
        click_block_idx: usize,
        click_row: usize,
        click_col: usize,
    ) -> bool {
        let editing = match self.editing.clone() {
            Some(e) => e,
            None => return false,
        };
        let (er, ec) = match editing.inner {
            crate::selection::InnerPath::Cell { row, col } => (row, col),
            _ => return false,
        };
        let editing_idx = match self.index_of_block_id(editing.block_id) {
            Some(i) => i,
            None => return false,
        };
        if click_block_idx == editing_idx && click_row == er && click_col == ec {
            return false;
        }
        let cell_text = match self.table_block_at(editing_idx) {
            Some(tb) => tb.rows.get(er).and_then(|row| row.get(ec)).cloned().unwrap_or_default(),
            None => return false,
        };
        if !cell_text.trim_start().starts_with("/=") {
            return false;
        }
        let addr = format!("{}{}", table_block::column_letter(click_col), click_row + 1);
        let new_text = match splice_first_empty_slot(&cell_text, &addr) {
            Some(t) => t,
            None => return false,
        };
        if let Some(tb) = self.table_block_at_mut(editing_idx) {
            if let Some(row) = tb.rows.get_mut(er) {
                if let Some(cell) = row.get_mut(ec) {
                    *cell = new_text;
                }
            }
        }
        self.eval_dirty = true;
        self.last_edit = Instant::now();
        true
    }

    pub(super) fn content(&self) -> &text_widget::Content {
        if let Some(tb) = self.text_block_at(self.focused_block) {
            return &tb.content;
        }
        if let Some(idx) = self.first_text_block_index() {
            if let Some(tb) = self.text_block_at(idx) {
                return &tb.content;
            }
        }
        &self.fallback_text
    }

    pub(super) fn content_mut(&mut self) -> &mut text_widget::Content {
        let target = if self
            .block_at(self.focused_block)
            .map(|b| b.as_any().is::<TextBlock>())
            .unwrap_or(false)
        {
            Some(self.focused_block)
        } else {
            self.first_text_block_index()
        };
        if let Some(idx) = target {
            let id = self.layout[idx];
            return &mut self
                .registry.get_mut(&id).unwrap()
                .as_any_mut()
                .downcast_mut::<TextBlock>()
                .unwrap()
                .content;
        }
        &mut self.fallback_text
    }

    pub(super) fn full_text(&self) -> String {
        let mut parts = Vec::new();
        for &id in &self.layout {
            if let Some(block) = self.registry.get(&id) {
                let md = block.to_md();
                if block.kind_tag() == "text" || !md.is_empty() {
                    parts.push(md);
                }
            }
        }
        parts.join("\n")
    }

    /// moves the focused content's cursor to the target position, clamping line and column
    pub(super) fn safe_move_to(&mut self, mut cursor: Cursor) {
        {
            let content = self.content();
            let line_count = content.line_count();
            if line_count == 0 {
                cursor.position.line = 0;
                cursor.position.column = 0;
            } else {
                if cursor.position.line >= line_count {
                    cursor.position.line = line_count - 1;
                }
                let line_len = content
                    .line(cursor.position.line)
                    .map(|l| l.text.len())
                    .unwrap_or(0);
                if cursor.position.column > line_len {
                    cursor.position.column = line_len;
                }
            }
            if let Some(sel) = cursor.selection.as_mut() {
                if line_count == 0 {
                    sel.line = 0;
                    sel.column = 0;
                } else {
                    if sel.line >= line_count {
                        sel.line = line_count - 1;
                    }
                    let sel_line_len = content
                        .line(sel.line)
                        .map(|l| l.text.len())
                        .unwrap_or(0);
                    if sel.column > sel_line_len {
                        sel.column = sel_line_len;
                    }
                }
            }
        }
        self.content_mut().move_to(cursor);
    }

    /// handles arrow, backspace, and delete at block boundaries
    pub(super) fn handle_block_boundary(&mut self, action: &text_widget::Action) -> bool {
        let idx = self.focused_block;
        if !self.text_block_at(idx).is_some() {
            return false;
        }

        match action {
            Action::Move(Motion::Up) | Action::Select(Motion::Up) => {
                let cursor = self.content().cursor();
                if cursor.position.line == 0 && idx > 0 {
                    self.set_focused_block(idx - 1);
                    return true;
                }
            }
            Action::Move(Motion::Down) | Action::Select(Motion::Down) => {
                let cursor = self.content().cursor();
                let line_count = self.content().line_count();
                if cursor.position.line + 1 >= line_count && idx + 1 < self.block_count() {
                    self.set_focused_block(idx + 1);
                    return true;
                }
            }
            Action::Edit(text_widget::Edit::Backspace) => {
                let cursor = self.content().cursor();
                if cursor.position.line == 0 && cursor.position.column == 0 && cursor.selection.is_none() {
                    if idx > 0 {
                        return self.merge_with_previous(idx);
                    }
                }
            }
            Action::Edit(text_widget::Edit::Delete) => {
                let cursor = self.content().cursor();
                let line_count = self.content().line_count();
                let last_line = line_count.saturating_sub(1);
                let last_line_text = self.content().line(last_line)
                    .map(|l| l.text.len())
                    .unwrap_or(0);
                if cursor.position.line == last_line
                    && cursor.position.column >= last_line_text
                    && cursor.selection.is_none()
                {
                    if idx + 1 < self.block_count() {
                        return self.merge_with_next(idx);
                    }
                }
            }
            _ => {}
        }
        false
    }

    /// per-frame focus synchronization with iced
    pub fn sync_focused_cell(&mut self, focused_id: Option<&WidgetId>) {
        for block in self.registry.values_mut() {
            if let Some(tb) = block.as_any_mut().downcast_mut::<TableBlock>() {
                tb.is_active = false;
            }
        }
        let Some(target_id) = focused_id else { return };
        for block in self.registry.values_mut() {
            let Some(tb) = block.as_any_mut().downcast_mut::<TableBlock>() else { continue };
            if tb.is_eval_result {
                continue;
            }
            let bid = tb.id;
            let rows = tb.rows.len();
            let cols = tb.col_widths.len();
            let mut hit: Option<(usize, usize)> = None;
            for r in 0..rows {
                for c in 0..cols {
                    let candidate = table_block::cell_id(bid, r, c);
                    if candidate == *target_id {
                        hit = Some((r, c));
                        break;
                    }
                }
                if hit.is_some() {
                    break;
                }
            }
            if let Some(rc) = hit {
                tb.focused_cell = Some(rc);
                tb.is_active = true;
                return;
            }
        }
    }

    /// index of the focused non-eval table with a selected cell, or None.
    pub(crate) fn active_table_index(&self) -> Option<usize> {
        self.focused_table_index()
    }

    /// focused block non-eval table check.
    pub(crate) fn table_is_focused_block(&self) -> bool {
        if let Some(block) = self.block_at(self.focused_block) {
            if let Some(tb) = block.as_any().downcast_ref::<TableBlock>() {
                return !tb.is_eval_result && tb.focused_cell.is_some();
            }
        }
        false
    }

    /// focused table whole-selection-mode check.
    pub(crate) fn focused_table_is_select_all(&self) -> bool {
        if let Some(block) = self.block_at(self.focused_block) {
            if let Some(tb) = block.as_any().downcast_ref::<TableBlock>() {
                return !tb.is_eval_result && tb.table_selected;
            }
        }
        false
    }

    /// returns (block_idx, row, total_rows) for the focused cell's table
    pub(crate) fn active_table_focused_row(&self) -> Option<(usize, usize, usize)> {
        let idx = self.active_table_index()?;
        let tb = self.table_block_at(idx)?;
        let (r, _c) = tb.focused_cell?;
        Some((idx, r, tb.rows.len()))
    }

    /// returns the focused block index for a non-eval table with a focused cell.
    pub(crate) fn focused_table_index(&self) -> Option<usize> {
        let block = self.block_at(self.focused_block)?;
        let tb = block.as_any().downcast_ref::<TableBlock>()?;
        if !tb.is_eval_result && tb.focused_cell.is_some() {
            Some(self.focused_block)
        } else {
            None
        }
    }

    /// focused-table selected-cell check, excluding edit mode.
    pub(crate) fn has_selected_cell_not_editing(&self) -> bool {
        if self.editing.is_some() {
            return false;
        }
        let Some(block) = self.block_at(self.focused_block) else {
            return false;
        };
        let Some(tb) = block.as_any().downcast_ref::<TableBlock>() else {
            return false;
        };
        !tb.is_eval_result && tb.focused_cell.is_some()
    }

    /// table-selection copy intercept check for Cmd+C.
    pub(crate) fn should_intercept_table_copy(&self) -> bool {
        if self.editing.is_some() { return false; }
        let Some(block) = self.block_at(self.focused_block) else { return false; };
        let Some(tb) = block.as_any().downcast_ref::<TableBlock>() else { return false; };
        !tb.selection.is_empty() || tb.spillover.is_some()
    }

    /// jumps the focused text block's internal scroll to the given fraction (0.0..1.0).
    pub(super) fn jump_to_fraction(&mut self, frac: f32) {
        let frac = frac.clamp(0.0, 1.0);
        let line_count = self.content().line_count().max(1);
        let target = ((line_count as f32 * frac) as usize).min(line_count.saturating_sub(1));
        self.content_mut().jump_to_line(target);
    }

    /// scrolls the viewport and places the cursor at the given line.
    pub(super) fn jump_to_line(&mut self, line: usize) {
        let clamped = line.min(self.content().line_count().saturating_sub(1));
        self.content_mut().jump_to_line(clamped);
        self.safe_move_to(crate::text_widget::Cursor {
            position: crate::text_widget::Position { line: clamped, column: 0 },
            selection: None,
        });
    }

    /// builds the clipboard payload from the focused table
    pub(super) fn copy_focused_table_selection(&self) -> Option<String> {
        let block = self.block_at(self.focused_block)?;
        let tb = block.as_any().downcast_ref::<TableBlock>()?;
        if !tb.selection.is_empty() {
            return tb.copy_selection_payload();
        }
        let (r, c) = tb.spillover?;
        tb.rows.get(r).and_then(|row| row.get(c)).cloned()
    }
}
