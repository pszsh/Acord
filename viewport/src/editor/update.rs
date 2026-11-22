use std::sync::Arc;
use std::time::Instant;

use iced_wgpu::core::widget::Id as WidgetId;

use crate::blocks::{self, BoxedBlock};
use crate::table_block::{self, TableBlock, TableMessage};
use crate::text_block::TextBlock;
use crate::text_widget::{self, Action, Cursor, Motion, Position};

use super::types::{
    ContextMenuState, CtxTarget, InlinePressState, LayoutMode, Message, RenderMode,
    ResizeDragState, ShellAction,
};
use super::block_editor_id;
use super::eval::parse_let_binding;
use super::styles::Style;
use super::text_ops::leading_whitespace;

impl super::EditorState {
    /// returns true for messages safe to dispatch in view mode
    pub(super) fn message_is_view_safe(message: &Message) -> bool {
        match message {
            Message::SetRenderMode(_) => true,
            Message::FocusBlock(_) => true,
            Message::TogglePreview => true,
            Message::MarkdownLink(_) => true,
            Message::ZoomIn | Message::ZoomOut | Message::ZoomReset => true,
            Message::Wheel(_) => true,
            Message::ToggleFind | Message::HideFind => true,
            Message::FindQueryChanged(_)
            | Message::FindNext
            | Message::FindPrev
            | Message::ToggleRegex => true,
            Message::ReplaceQueryChanged(_) => true,
            Message::TableMoveUp
            | Message::TableMoveDown
            | Message::TableMoveLeft
            | Message::TableMoveRight => true,
            Message::SelectAllBlocks => true,
            Message::ShowContextMenu { .. } | Message::HideContextMenu => true,
            Message::HoverPreview(_) | Message::OpenPreview { .. } | Message::ClosePreviews => true,
            Message::TableMsg(_, TableMessage::OpenPreview(_)) => true,
            Message::OpenSectionMenu { .. } | Message::PickSectionLanguage { .. } => true,
            Message::ShowObjectContextMenu { .. }
            | Message::PinObject(_)
            | Message::UnpinObject(_)
            | Message::SetObjectMode { .. } => true,
            Message::ToggleMenu(_) | Message::CloseMenu | Message::Shell(_) | Message::Resolve(_) => true,
            Message::CopyLiteral(_) | Message::CopyFocusedTableSelection => true,
            Message::InlineResultPress { .. } | Message::InlineResultRelease => true,
            Message::EvalAll => true,
            Message::EditorAction(action) | Message::BlockAction(_, action) => {
                !action.is_edit()
            }
            _ => false,
        }
    }

    /// dispatches a text-widget action through the editor's edit pipeline.
    /// re-renders all math at the current font size and refreshes the eval layers.
    fn rescale_math(&mut self) {
        self.math_cache.clear();
        if matches!(self.render_mode, RenderMode::Live | RenderMode::View) {
            self.run_eval_all();
        }
    }

    pub(super) fn handle_editor_action(&mut self, action: text_widget::Action) {
        let is_edit = action.is_edit();
        let is_enter = matches!(&action, Action::Edit(text_widget::Edit::Enter));
        let is_paste = matches!(&action, Action::Edit(text_widget::Edit::Paste(_)));
        let is_select_word = matches!(&action, Action::SelectWord);
        let is_click = matches!(&action, Action::Click(_));

        if is_edit || matches!(&action, Action::Click(_)) {
            self.color_picker = None;
        }

        if let Some(kind) = Self::classify_edit(&action) {
            self.maybe_snapshot(kind);
        }

        if matches!(&action, Action::Scroll { .. }) {
            self.viewing.mark_scrolled();
        }

        let smart_backspace_count: Option<usize> =
            if matches!(&action, Action::Edit(text_widget::Edit::Backspace)) {
                let cursor = self.content().cursor();
                if cursor.selection.is_none() && cursor.position.column > 0 {
                    let line_text = self
                        .content()
                        .line(cursor.position.line)
                        .map(|l| l.text.to_string())
                        .unwrap_or_default();
                    let col = cursor.position.column.min(line_text.len());
                    let prefix = &line_text[..col];
                    if !prefix.is_empty() && prefix.chars().all(|c| c == ' ') {
                        let tab = self.tab_width();
                        let n = (col - 1) % tab + 1;
                        if n > 1 { Some(n) } else { None }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

        let dedent = if let text_widget::Action::Edit(text_widget::Edit::Insert(ch)) = &action {
            matches!(ch, '}' | ']' | ')').then(|| {
                let cursor = self.content().cursor();
                let line_text = self.content().line(cursor.position.line)
                    .map(|l| l.text.to_string())
                    .unwrap_or_default();
                let prefix = &line_text[..cursor.position.column];
                if prefix.chars().all(|c| c == ' ' || c == '\t') && prefix.len() >= 4 {
                    Some(prefix.len())
                } else {
                    None
                }
            }).flatten()
        } else {
            None
        };

        let handled_boundary = self.handle_block_boundary(&action);
        if !handled_boundary {
            if let Some(n) = smart_backspace_count {
                for _ in 0..n {
                    self.content_mut().perform(text_widget::Action::Edit(
                        text_widget::Edit::Backspace,
                    ));
                }
            } else {
                self.content_mut().perform(action);
            }
        }

        if is_click {
            self.toggle_task_at_cursor();
        }

        if is_enter && !handled_boundary {
            let cursor = self.content().cursor();
            if cursor.position.line > 0 {
                let prev_line = self
                    .content()
                    .line(cursor.position.line - 1)
                    .map(|l| l.text.to_string())
                    .unwrap_or_default();
                let base = leading_whitespace(&prev_line).to_string();
                let trimmed = prev_line.trim_end();
                let opens_block = matches!(
                    trimmed.as_bytes().last(),
                    Some(b'{' | b'[' | b'(')
                );
                let indent = if opens_block {
                    format!("{base}{}", " ".repeat(self.tab_width()))
                } else {
                    base
                };
                if !indent.is_empty() {
                    self.content_mut().perform(text_widget::Action::Edit(
                        text_widget::Edit::Paste(Arc::new(indent)),
                    ));
                }
            }
        }

        if let Some(col) = dedent {
            let remove = col.min(4);
            self.content_mut().perform(text_widget::Action::Move(Motion::Left));
            for _ in 0..remove {
                self.content_mut().perform(text_widget::Action::Edit(
                    text_widget::Edit::Backspace,
                ));
            }
            self.content_mut().perform(text_widget::Action::Move(Motion::Right));
        }

        if is_edit {
            self.last_edit = Instant::now();
            self.reparse();

            if self.render_mode == RenderMode::Live {
                if is_enter || is_paste {
                    self.check_block_structure();
                }
                self.eval_dirty = true;
            }
        }

        if is_select_word {
            self.detect_color_picker();
        }
    }

    pub(super) fn toggle_task_at_cursor(&mut self) -> bool {
        let cursor = self.content().cursor();
        let line_idx = cursor.position.line;
        let col = cursor.position.column;
        let text = self.content().text();
        let Some((_, marker)) = crate::syntax::task_markers(&text)
            .into_iter()
            .find(|(li, _)| *li == line_idx)
        else {
            return false;
        };
        if col < marker.open || col > marker.close {
            return false;
        }
        let Some(line_text) = text.split('\n').nth(line_idx).map(|l| l.to_string()) else {
            return false;
        };
        let Some(block_id) = self.layout.get(self.focused_block).copied() else { return false };
        let Some(idx) = self.index_of_block_id(block_id) else { return false };

        self.push_undo_snapshot();
        self.redo_stack.clear();

        let new_line = marker.toggled(&line_text);
        {
            let Some(tb) = self.text_block_at_mut(idx) else { return false };
            let mut out = String::with_capacity(text.len() + 1);
            for (li, line) in text.split('\n').enumerate() {
                if li > 0 {
                    out.push('\n');
                }
                if li == line_idx {
                    out.push_str(&new_line);
                } else {
                    out.push_str(line);
                }
            }
            let mut new_content = crate::text_widget::Content::with_text(&out);
            new_content.move_to(crate::text_widget::Cursor {
                position: crate::text_widget::Position {
                    line: line_idx,
                    column: col.min(new_line.len()),
                },
                selection: None,
            });
            tb.content = new_content;
        }
        self.eval_dirty = true;
        self.last_edit = Instant::now();
        self.reparse();
        true
    }

    pub(super) fn detect_color_picker(&mut self) {
        let cursor = self.content().cursor();
        let line = cursor.position.line;
        let col = cursor.position.column;
        let line_text = self.content().line(line).map(|l| l.text.to_string()).unwrap_or_default();
        match crate::color_picker::find_hex_color(&line_text, col) {
            Some((start, end, (r, g, b, a))) => {
                let (h, s, v) = crate::color_picker::rgb_to_hsv(r, g, b);
                let Some(block_id) = self.layout.get(self.focused_block).copied() else { return };
                self.push_undo_snapshot();
                self.redo_stack.clear();
                self.color_picker = Some(super::types::ColorPickerState {
                    block_id, line, start, end, h, s, v, a,
                    anchor: self.cursor_pos,
                });
            }
            None => self.color_picker = None,
        }
    }

    pub(super) fn apply_color_picker(&mut self, cp: &mut super::types::ColorPickerState) {
        let (r, g, b) = crate::color_picker::hsv_to_rgb(cp.h, cp.s, cp.v);
        let hex = crate::color_picker::format_hex(r, g, b, cp.a);
        let Some(idx) = self.index_of_block_id(cp.block_id) else { return };
        {
            let Some(tb) = self.text_block_at_mut(idx) else { return };
            let text = tb.content.text();
            let mut out = String::with_capacity(text.len() + hex.len());
            for (li, line) in text.split('\n').enumerate() {
                if li > 0 { out.push('\n'); }
                if li == cp.line && cp.start <= cp.end && cp.end <= line.len() {
                    out.push_str(&line[..cp.start]);
                    out.push_str(&hex);
                    out.push_str(&line[cp.end..]);
                } else {
                    out.push_str(line);
                }
            }
            let mut new_content = crate::text_widget::Content::with_text(&out);
            new_content.move_to(crate::text_widget::Cursor {
                position: crate::text_widget::Position { line: cp.line, column: cp.start + hex.len() },
                selection: None,
            });
            tb.content = new_content;
        }
        cp.end = cp.start + hex.len();
        self.eval_dirty = true;
        self.last_edit = Instant::now();
    }

    /// replaces the currently-selected match with the find-bar replacement text.
    pub(super) fn handle_replace_one(&mut self) {
        if self.find.matches.is_empty() || self.find.query.is_empty() {
            return;
        }
        self.push_undo_snapshot();
        self.redo_stack.clear();

        let clean = self.get_clean_text();
        let m = &self.find.matches[self.find.current];
        if m.byte_start > clean.len() || m.byte_end > clean.len() {
            return;
        }

        let replacement = if self.find.regex_mode {
            expand_regex_replacement(&self.find.query, &clean[m.byte_start..m.byte_end], &self.find.replacement)
        } else {
            self.find.replacement.clone()
        };

        let new_text = format!("{}{}{}", &clean[..m.byte_start], replacement, &clean[m.byte_end..]);
        self.set_text(&new_text);
        self.run_eval();
        self.update_find_matches();
        if !self.find.matches.is_empty() {
            self.find.current = self.find.current.min(self.find.matches.len() - 1);
            self.navigate_to_match();
        }
    }

    /// replaces every find-bar match across the document in one pass.
    pub(super) fn handle_replace_all(&mut self) {
        if self.find.matches.is_empty() || self.find.query.is_empty() {
            return;
        }
        self.push_undo_snapshot();
        self.redo_stack.clear();

        let clean = self.get_clean_text();
        let place = self.cursor_place();

        if self.find.regex_mode && let Ok(re) = regex::Regex::new(&self.find.query) {
            let result = re.replace_all(&clean, self.find.replacement.as_str()).into_owned();
            self.set_text(&result);
            self.run_eval();
            self.update_find_matches();
            self.keep_place(place);
            return;
        }

        let mut result = String::with_capacity(clean.len());
        let mut pos = 0;
        for m in &self.find.matches {
            if m.byte_start >= pos && m.byte_end <= clean.len() {
                result.push_str(&clean[pos..m.byte_start]);
                result.push_str(&self.find.replacement);
                pos = m.byte_end;
            }
        }
        result.push_str(&clean[pos..]);
        self.set_text(&result);
        self.run_eval();
        self.update_find_matches();
        self.keep_place(place);
    }

    fn selection_mode(&self) -> table_block::SelectionMode {
        use table_block::SelectionMode;
        match (self.mods.logo(), self.mods.shift()) {
            (true, true) => SelectionMode::Subtract,
            (true, false) => SelectionMode::Toggle,
            (false, true) => SelectionMode::Extend,
            (false, false) => SelectionMode::Replace,
        }
    }

    /// dispatches a TableMessage at block index, intercepting promote, delete, and context-menu cases.
    pub(super) fn handle_table_msg(&mut self, idx: usize, tmsg: TableMessage) {
        match &tmsg {
            TableMessage::OpenPreview(entry) => {
                self.open_preview(*entry, None, 0);
                return;
            }
            TableMessage::PromoteCornerPress => {
                self.begin_promote_table_corner(idx);
                return;
            }
            TableMessage::PromoteCornerRelease => {
                if let Some(pd) = self.promote_drag.take()
                    && !pd.escalated
                    && let Some(fb_idx) = pd.fallback_table_idx
                {
                    self.update(Message::TableMsg(fb_idx, TableMessage::SelectAll));
                }
                return;
            }
            _ => {}
        }
        let structural = matches!(
            &tmsg,
            TableMessage::InsertRowAbove
                | TableMessage::InsertRowBelow
                | TableMessage::DeleteRow
                | TableMessage::InsertColLeft
                | TableMessage::InsertColRight
                | TableMessage::DeleteCol
                | TableMessage::AddRow
                | TableMessage::AddColumn
        );
        if matches!(&tmsg, TableMessage::DeleteCol)
            && let Some(tb) = self.table_block_at(idx)
            && !tb.is_eval_result
            && tb.rows.first().map(|r| r.len()).unwrap_or(0) <= 1
        {
            self.update(Message::DeleteCurrentTable);
            return;
        }
        if matches!(&tmsg, TableMessage::DeleteTable) {
            if let Some(tb) = self.table_block_at_mut(idx) {
                if tb.focused_cell.is_none() {
                    tb.focused_cell = Some((0, 0));
                }
                tb.is_active = true;
            }
            self.update(Message::DeleteCurrentTable);
            return;
        }
        if let TableMessage::ContextMenu(r, c) = &tmsg {
            let (r, c) = (*r, *c);
            if let Some(tb) = self.table_block_at_mut(idx) {
                if !tb.selection.contains(&(r, c)) {
                    tb.apply_click_selection(r, c, table_block::SelectionMode::Replace);
                    tb.end_drag_select();
                }
                tb.focused_cell = Some((r, c));
                tb.is_active = true;
            }
            self.focused_block = idx;
            self.update(Message::ShowContextMenu { block_idx: idx });
            return;
        }
        let select_all = matches!(&tmsg, TableMessage::SelectAll);
        let clear_all = matches!(&tmsg, TableMessage::ClearAll);
        let checkbox_toggle = matches!(
            &tmsg,
            TableMessage::ToggleCheck(_) | TableMessage::ToggleCheckAll
        );
        if clear_all || checkbox_toggle {
            self.push_undo_snapshot();
            self.redo_stack.clear();
        }
        if structural {
            self.push_undo_snapshot();
        }

        let select_target = if let TableMessage::SelectCell(r, c) = &tmsg {
            Some((*r, *c))
        } else {
            None
        };

        if let Some((r, c)) = select_target && self.try_fill_formula_slot(idx, r, c) {
            return;
        }
        let edit_target = if let TableMessage::EditCell(r, c) = &tmsg {
            Some((*r, *c))
        } else {
            None
        };
        let line_target = match &tmsg {
            TableMessage::RowHeaderPress(r, _) => Some(table_block::Line::Row(*r)),
            TableMessage::ColHeaderPress(c) => Some(table_block::Line::Col(*c)),
            _ => None,
        };

        let mode = self.selection_mode();

        if let Some(tb) = self.table_block_at_mut(idx) {
            tb.handle(tmsg);
        }

        if let Some((r, c)) = select_target {
            if let Some(tb) = self.table_block_at_mut(idx) {
                tb.apply_click_selection(r, c, mode);
            }
            self.set_selected_cell(idx, r, c);
        }
        if let Some(line) = line_target
            && let Some(tb) = self.table_block_at_mut(idx)
            && !tb.is_eval_result
        {
            tb.apply_line_selection(line, mode);
            if let Some((r, c)) = tb.focused_cell {
                self.set_selected_cell(idx, r, c);
            }
        }
        if let Some((r, c)) = edit_target {
            self.set_editing_cell(idx, r, c);
        }
        if select_all {
            self.focused_block = idx;
            self.editing = None;
            if let Some(block) = self.block_at(idx) {
                let path = crate::selection::NodePath::block(block.id());
                self.selection = crate::selection::Selection::Caret(path.clone());
                self.focus = Some(path);
            }
        }
        if clear_all || checkbox_toggle {
            self.eval_dirty = true;
            self.last_edit = Instant::now();
            self.reparse();
        }

        if structural {
            self.recount_block_lines();
            if let Some(tb) = self.table_block_at(idx) && let Some((r, c)) = tb.focused_cell {
                self.pending_focus = Some(table_block::cell_id(tb.id, r, c));
            }
            self.reparse();
        }
    }

    pub fn update(&mut self, message: Message) {
        #[cfg(debug_assertions)]
        println!("Received message: {:?}", message);
        if (self.render_mode == RenderMode::View || self.conflict.is_some())
            && !Self::message_is_view_safe(&message)
        {
            return;
        }

        let preserve_doc_selection = matches!(
            &message,
            Message::SelectAllBlocks
                | Message::ClearAllBlocks
                | Message::DeleteAllBlocks
        );
        if !preserve_doc_selection && self.all_blocks_selected {
            self.all_blocks_selected = false;
        }

        let preserve_context_menu = matches!(
            &message,
            Message::ShowContextMenu { .. }
            | Message::ShowObjectContextMenu { .. }
            | Message::ShowTextContextMenu(_)
            | Message::OpenSectionMenu { .. }
            | Message::FocusedTableOp(..)
            | Message::TableMsg(_, TableMessage::CursorMove(_,_))
            | Message::TableMsg(_, TableMessage::CellEnter(_,_))
            | Message::HideContextMenu
        );
        if !preserve_context_menu && self.context_menu.is_some() {
            self.context_menu = None;
        }

        let preserve_menu_strip = matches!(
            &message,
            Message::ToggleMenu(_),
        );
        if !preserve_menu_strip && self.menu_open.is_some() {
            self.menu_open = None;
        }

        match message {
            Message::EditorAction(action) => self.handle_editor_action(action),
            Message::InsertTable => {
                self.push_undo_snapshot();

                let rows: Vec<Vec<String>> = vec![
                    vec!["Header 1".into(), "Header 2".into(), "Header 3".into()],
                    vec!["".into(), "".into(), "".into()],
                    vec!["".into(), "".into(), "".into()],
                ];
                let new_id = blocks::next_id();
                let mut new_table = TableBlock::new(new_id, rows, 0);
                new_table.focused_cell = Some((1, 0));
                let new_block: BoxedBlock = Box::new(new_table);

                let insert_at = (self.focused_block + 1).min(self.block_count());
                self.insert_block(insert_at, new_block);
                self.recount_block_lines();
                self.set_editing_cell(insert_at, 1, 0);
                self.reparse();
            }
            Message::ToggleBold => self.toggle_style(Style::Bold),
            Message::ToggleItalic => self.toggle_style(Style::Italic),
            Message::ToggleStrike => self.toggle_style(Style::Strike),
            Message::ToggleUnderline => self.toggle_style(Style::Underline),
            Message::ClearStyle => self.clear_style(),
            Message::Wheel(delta) => self.turn_wheel(delta, Instant::now()),
            Message::WrapWith(open, close) => self.toggle_wrap(open, close),
            Message::ToggleBlockquote => self.toggle_blockquote(),
            Message::AutoPair(open, close) => self.auto_pair(open, close),
            Message::FixUp => self.fix_up(),
            Message::Evaluate => {
                self.run_eval();
            }
            Message::EvalAll => {
                self.run_eval_all();
            }
            Message::SmartEval => {
                let cursor = self.content().cursor();
                let text = self.content().text();
                let lines: Vec<&str> = text.lines().collect();
                let line_idx = cursor.position.line;
                if line_idx < lines.len() {
                    let line = lines[line_idx].trim();
                    let varname = self.new_setup_interpreter()
                        .hook_eval_binding_name(line)
                        .or_else(|| parse_let_binding(line));
                    if let Some(varname) = varname {
                        let insert = format!("\n/= {varname}");
                        self.content_mut().perform(text_widget::Action::Move(Motion::End));
                        self.content_mut().perform(text_widget::Action::Edit(
                            text_widget::Edit::Paste(Arc::new(insert)),
                        ));
                        self.reparse();
                        self.run_eval();
                    }
                }
            }
            Message::TogglePreview => {
                self.preview = !self.preview;
                if self.preview {
                    self.reparse();
                }
            }
            Message::MarkdownLink(_url) => {}
            Message::ZoomIn => {
                self.font_size = (self.font_size + 1.0).min(48.0);
                self.rescale_math();
            }
            Message::ZoomOut => {
                self.font_size = (self.font_size - 1.0).max(8.0);
                self.rescale_math();
            }
            Message::ZoomReset => {
                self.font_size = crate::spacing::Spacing::DEFAULT_SIZE;
                self.rescale_math();
            }
            Message::Undo => {
                self.perform_undo();
            }
            Message::Redo => {
                self.perform_redo();
            }
            Message::ToggleFind => {
                self.find.visible = !self.find.visible;
                if self.find.visible {
                    self.pending_focus = Some(WidgetId::from(self.ids.find.clone()));
                }
            }
            Message::HideFind => {
                self.find.visible = false;
            }
            Message::FindQueryChanged(q) => {
                self.find.query = q;
                self.update_find_matches();
                if !self.find.matches.is_empty() {
                    self.find.current = 0;
                    self.navigate_to_match();
                }
            }
            Message::FindNext => {
                if !self.find.matches.is_empty() {
                    self.find.current = (self.find.current + 1) % self.find.matches.len();
                    self.navigate_to_match();
                }
            }
            Message::FindPrev => {
                if !self.find.matches.is_empty() {
                    self.find.current = if self.find.current == 0 {
                        self.find.matches.len() - 1
                    } else {
                        self.find.current - 1
                    };
                    self.navigate_to_match();
                }
            }
            Message::ReplaceQueryChanged(r) => {
                self.find.replacement = r;
            }
            Message::ReplaceOne => self.handle_replace_one(),
            Message::ReplaceAll => self.handle_replace_all(),
            Message::ToggleRegex => {
                self.find.regex_mode = !self.find.regex_mode;
                self.update_find_matches();
                if !self.find.matches.is_empty() {
                    self.find.current = 0;
                    self.navigate_to_match();
                }
            }
            Message::TableMsg(idx, tmsg) => self.handle_table_msg(idx, tmsg),
            Message::DeleteCurrentTable => {
                if let Some(target) = self.focused_table_index() {
                    self.push_undo_snapshot();
                    self.redo_stack.clear();
                    self.remove_block(target);
                    if self.layout.is_empty() {
                        let lang = self.lang_str();
                        self.push_block(Box::new(TextBlock::new(blocks::next_id(), "", 0, lang)));
                    }
                    self.recount_block_lines();
                    let new_focus = target.min(self.block_count().saturating_sub(1));
                    self.set_focused_block(new_focus);
                    if let Some(tb) = self.text_block_at(new_focus) {
                        self.pending_focus = Some(block_editor_id(tb.id));
                    }
                    self.reparse();
                }
            }
            Message::FocusedTableOp(tmsg) => {
                if let Some(idx) = self.focused_table_index() {
                    self.update(Message::TableMsg(idx, tmsg));
                }
            }
            Message::TableTab => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                let Some((cur_r, cur_c)) = tb.focused_cell else { return };
                let col_count = tb.col_count();
                if cur_c + 1 >= col_count {
                    self.update(Message::TableMsg(idx, TableMessage::AddColumn));
                }
                self.set_editing_cell(idx, cur_r, cur_c + 1);
            }
            Message::TableShiftTab => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                let Some((cur_r, cur_c)) = tb.focused_cell else { return };
                if cur_c == 0 { return; }
                self.set_editing_cell(idx, cur_r, cur_c - 1);
            }
            Message::TableEnter => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                let Some((cur_r, cur_c)) = tb.focused_cell else { return };
                let row_count = tb.row_count();
                if cur_r + 1 >= row_count {
                    self.update(Message::TableMsg(idx, TableMessage::AddRow));
                }
                self.set_editing_cell(idx, cur_r + 1, cur_c);
            }
            Message::EscapeTableUp(table_idx) => {
                self.escape_table_up(table_idx);
            }
            Message::EscapeTableDown(table_idx) => {
                self.escape_table_down(table_idx);
            }
            Message::ExitCellEdit => {
                if let Some(path) = self.editing.clone() {
                    self.editing = None;
                    if let crate::selection::InnerPath::Cell { row, col } = path.inner {
                        for i in 0..self.block_count() {
                            if let Some(tb) = self.block_at(i).and_then(|b| b.as_any().downcast_ref::<TableBlock>())
                                && tb.id == path.block_id
                            {
                                self.set_selected_cell(i, row, col);
                                break;
                            }
                        }
                    }
                }
            }
            Message::EnterCellEditWithChar(c) => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                let Some((r, col)) = tb.focused_cell else { return };
                if let Some(tb) = self.table_block_at_mut(idx)
                    && r < tb.rows.len() && col < tb.rows[r].len()
                {
                    tb.rows[r][col] = c.to_string();
                }
                self.set_editing_cell(idx, r, col);
            }
            Message::TableMoveUp => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                let block_id = tb.id;
                let Some((cur_r, cur_c)) = tb.focused_cell else { return };
                if cur_r == 0 {
                    return;
                }
                if let Some(tb) = self.table_block_at_mut(idx) {
                    tb.apply_click_selection(
                        cur_r - 1,
                        cur_c,
                        crate::table_block::SelectionMode::Replace,
                    );
                }
                self.pending_focus = Some(table_block::cell_id(block_id, cur_r - 1, cur_c));
            }
            Message::TableMoveDown => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                let block_id = tb.id;
                let Some((cur_r, cur_c)) = tb.focused_cell else { return };
                let row_count = tb.row_count();
                if cur_r + 1 >= row_count {
                    return;
                }
                if let Some(tb) = self.table_block_at_mut(idx) {
                    tb.apply_click_selection(
                        cur_r + 1,
                        cur_c,
                        crate::table_block::SelectionMode::Replace,
                    );
                }
                self.pending_focus = Some(table_block::cell_id(block_id, cur_r + 1, cur_c));
            }
            Message::TableMoveLeft => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                let block_id = tb.id;
                let Some((cur_r, cur_c)) = tb.focused_cell else { return };
                if cur_c == 0 {
                    return;
                }
                if let Some(tb) = self.table_block_at_mut(idx) {
                    tb.apply_click_selection(
                        cur_r,
                        cur_c - 1,
                        crate::table_block::SelectionMode::Replace,
                    );
                }
                self.pending_focus = Some(table_block::cell_id(block_id, cur_r, cur_c - 1));
            }
            Message::TableMoveRight => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                let block_id = tb.id;
                let Some((cur_r, cur_c)) = tb.focused_cell else { return };
                let col_count = tb.col_count();
                if cur_c + 1 >= col_count {
                    return;
                }
                if let Some(tb) = self.table_block_at_mut(idx) {
                    tb.apply_click_selection(
                        cur_r,
                        cur_c + 1,
                        crate::table_block::SelectionMode::Replace,
                    );
                }
                self.pending_focus = Some(table_block::cell_id(block_id, cur_r, cur_c + 1));
            }
            Message::ClearSelectedCell => {
                if self.editing.is_some() {
                    return;
                }
                let Some(idx) = self.focused_table_index() else { return };
                let Some(tb) = self.table_block_at(idx) else { return };
                if tb.is_eval_result {
                    return;
                }
                let targets: Vec<(usize, usize)> = if !tb.selection.is_empty() {
                    tb.selection.iter().copied().collect()
                } else if let Some(rc) = tb.focused_cell {
                    vec![rc]
                } else {
                    return;
                };
                self.push_undo_snapshot();
                self.redo_stack.clear();
                if let Some(tb) = self.table_block_at_mut(idx) {
                    for (r, c) in targets {
                        if r < tb.rows.len() && c < tb.rows[r].len() {
                            tb.rows[r][c].clear();
                        }
                    }
                }
                self.eval_dirty = true;
                self.last_edit = Instant::now();
                self.reparse();
            }
            Message::SelectAllBlocks => {
                self.enter_editor_mode();
                self.content_mut().perform(text_widget::Action::Move(Motion::DocumentStart));
                self.content_mut().perform(text_widget::Action::Select(Motion::DocumentEnd));
            }
            Message::SetRenderMode(mode) => {
                let place = self.cursor_place();
                match mode {
                    RenderMode::Live => {
                        if self.render_mode == RenderMode::Editor {
                            self.exit_editor_mode();
                        } else if self.render_mode == RenderMode::View {
                            self.render_mode = RenderMode::Live;
                            self.reparse();
                            if let Some(tb) = self.text_block_at(self.focused_block) {
                                self.pending_focus = Some(block_editor_id(tb.id));
                            }
                        }
                        self.run_eval_all();
                    }
                    RenderMode::Editor => self.enter_editor_mode(),
                    RenderMode::View => {
                        self.enter_view_mode();
                        self.run_eval_all();
                    }
                }
                if let Some(place) = place {
                    self.restore_place(place);
                    self.focus_cursor_block();
                }
            }
            Message::ClearAllBlocks => {
                self.push_undo_snapshot();
                self.redo_stack.clear();
                self.clear_blocks();
                let lang = self.lang_str();
                self.push_block(Box::new(TextBlock::new(
                    blocks::next_id(),
                    "",
                    0,
                    lang,
                )));
                self.recount_block_lines();
                self.set_focused_block(0);
                self.all_blocks_selected = false;
                self.eval_dirty = true;
                self.last_edit = Instant::now();
                self.reparse();
            }
            Message::ShowContextMenu { block_idx } => {
                self.context_menu = Some(ContextMenuState {
                    target: CtxTarget::TableCell { block_idx },
                    x: self.cursor_pos.x,
                    y: self.cursor_pos.y,
                });
            }
            Message::ShowTextContextMenu(block_idx) => {
                if block_idx != self.focused_block && block_idx < self.block_count() {
                    self.set_focused_block(block_idx);
                }
                self.context_menu = Some(ContextMenuState {
                    target: CtxTarget::Text,
                    x: self.cursor_pos.x,
                    y: self.cursor_pos.y,
                });
            }
            Message::ShowObjectContextMenu { node_id } => {
                self.context_menu = Some(ContextMenuState {
                    target: CtxTarget::Object(node_id),
                    x: self.cursor_pos.x,
                    y: self.cursor_pos.y,
                });
            }
            Message::PinObject(node_id) => {
                self.object_modes.insert(node_id.clone(), LayoutMode::Free);
                self.ensure_placement_at_cursor(node_id);
            }
            Message::UnpinObject(node_id) => {
                self.free_placements.remove(&node_id);
                self.object_modes.remove(&node_id);
                if self.active_free.as_ref() == Some(&node_id) {
                    self.active_free = None;
                }
            }
            Message::HideContextMenu => {
                self.context_menu = None;
            }
            Message::OpenSectionMenu { block_id, start, below } => {
                self.open_section_menu(block_id, start, below);
            }
            Message::PickSectionLanguage { at, choice } => {
                self.pick_section_language(at, choice);
            }
            Message::ToggleMenu(super::MenuCategory::Held) if self.held.only().is_some() => {
                self.menu_open = None;
                self.pending_shell_action = self.held.only();
            }
            Message::ToggleMenu(cat) => {
                self.menu_open = if self.menu_open == Some(cat) { None } else { Some(cat) };
            }
            Message::CloseMenu => {
                self.menu_open = None;
            }
            Message::Resolve(choice) => {
                let conflicted = self.apply_resolution(choice);
                self.pending_shell_action = Some(ShellAction::Resolved { choice, conflicted });
            }
            Message::ShowSettingsTab(tab) => {
                self.settings_tab = tab;
            }
            Message::Shell(action) => {
                self.menu_open = None;
                match action {
                    ShellAction::Settings => {
                        self.settings_open = !self.settings_open;
                    }
                    other => {
                        self.pending_shell_action = Some(other);
                    }
                }
            }
            Message::CopyLiteral(text) => {
                self.pending_clipboard = Some(text);
            }
            Message::CopyFocusedTableSelection => {
                if let Some(text) = self.copy_focused_table_selection() {
                    self.pending_clipboard = Some(text);
                }
            }
            Message::CutFocusedTableSelection => {
                if let Some(text) = self.copy_focused_table_selection() {
                    self.pending_clipboard = Some(text);
                    self.update(Message::ClearSelectedCell);
                }
            }
            Message::PasteIntoFocusedTable => {
                let Some(idx) = self.focused_table_index() else { return };
                let Some(text) = crate::handle::clipboard_text() else { return };
                let grid = table_block::parse_tsv(&text);
                if grid.is_empty() {
                    return;
                }
                self.push_undo_snapshot();
                self.redo_stack.clear();
                if let Some(tb) = self.table_block_at_mut(idx) {
                    tb.paste_grid(&grid);
                }
                self.recount_block_lines();
                self.eval_dirty = true;
                self.last_edit = Instant::now();
                self.reparse();
            }
            Message::DeleteAllBlocks => {
                self.push_undo_snapshot();
                self.redo_stack.clear();
                self.clear_blocks();
                let lang = self.lang_str();
                self.push_block(Box::new(TextBlock::new(
                    blocks::next_id(),
                    "",
                    0,
                    lang,
                )));
                self.recount_block_lines();
                self.all_blocks_selected = false;
                self.set_focused_block(0);
                if let Some(tb) = self.text_block_at(0) {
                    self.pending_focus = Some(block_editor_id(tb.id));
                }
                self.eval_dirty = true;
                self.last_edit = Instant::now();
                self.reparse();
            }
            Message::IndentTab => {
                let tab = self.tab_width();
                let col = self.content().cursor().position.column;
                let to_next_stop = tab - (col % tab);
                let spaces = " ".repeat(to_next_stop);
                self.content_mut().perform(text_widget::Action::Edit(
                    text_widget::Edit::Paste(Arc::new(spaces)),
                ));
                self.last_edit = Instant::now();
                self.eval_dirty = true;
                self.reparse();
            }
            Message::OutdentTab => {
                let tab = self.tab_width();
                let cursor = self.content().cursor();
                let line_text = self
                    .content()
                    .line(cursor.position.line)
                    .map(|l| l.text.to_string())
                    .unwrap_or_default();
                let leading: usize = line_text
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .count();
                if leading == 0 {
                    return;
                }
                let remove = leading.min(tab);
                self.content_mut().perform(text_widget::Action::Move(Motion::Home));
                for _ in 0..remove {
                    self.content_mut().perform(text_widget::Action::Edit(
                        text_widget::Edit::Delete,
                    ));
                }
                let new_col = cursor.position.column.saturating_sub(remove);
                self.safe_move_to(Cursor {
                    position: Position {
                        line: cursor.position.line,
                        column: new_col,
                    },
                    selection: None,
                });
                self.last_edit = Instant::now();
                self.eval_dirty = true;
                self.reparse();
            }
            Message::BlockAction(idx, action) => {
                if idx < self.block_count() {
                    self.set_focused_block(idx);
                }
                self.update(Message::EditorAction(action));
            }
            Message::FocusBlock(idx) => {
                if idx < self.block_count() {
                    self.set_focused_block(idx);
                }
            }
            Message::InlineResultPress { block_id, after_line } => {
                self.inline_press = Some(InlinePressState {
                    block_id,
                    after_line,
                    started_at: Instant::now(),
                    fired_long_press: false,
                });
            }
            Message::InlineResultRelease => {
                self.inline_press = None;
            }
            Message::InlineResultDoubleClick { block_id, after_line } => {
                self.inline_press = None;
                self.handle_result_extract(block_id, after_line);
            }
            Message::TreeToggle { block_id, after_line, path } => {
                self.toggle_tree_fold(block_id, after_line, path);
            }
            Message::TreeAct(act) => {
                self.take_up_act(act);
            }
            Message::BlockPromotePress(block_id) => {
                self.begin_promote_block(block_id);
            }
            Message::OpenHeading(block_id) => {
                self.promote_drag = None;
                self.active_free = None;
                self.open_heading(block_id);
            }
            Message::OpenNote { line } => self.open_note(line),
            Message::HoverPreview(over) => self.hover_preview(over),
            Message::OpenPreview { entry, at, depth } => self.open_preview(entry, at, depth),
            Message::ClosePreviews => self.previews.clear(),
            Message::ImagePromotePress { block_id, after_line, src } => {
                self.begin_promote_image(block_id, after_line, src);
            }
            Message::PromoteRelease => {
                let reordered = self.promote_drag.as_ref()
                    .map(|pd| pd.reorder_target.is_some())
                    .unwrap_or(false);
                self.promote_drag = None;
                if reordered {
                    self.eval_dirty = true;
                    self.reparse();
                }
            }
            Message::ResizePress { node_id, horiz, vert } => {
                if !matches!(self.render_mode, RenderMode::Live) { return; }
                let Some(p) = self.free_placements.get(&node_id).copied() else { return };
                // a resize band only renders for the active node
                self.active_free = Some(node_id.clone());
                self.resize_drag = Some(ResizeDragState {
                    node_id,
                    start_cursor: self.cursor_pos,
                    start_size: (p.w, p.h),
                    axes: (horiz, vert),
                    snapshot_pushed: false,
                });
            }
            Message::ResizeRelease => {
                self.resize_drag = None;
            }
            Message::DeselectFree => {
                self.active_free = None;
                self.resize_drag = None;
                self.promote_drag = None;
                self.all_blocks_selected = false;
            }
            Message::SetLayoutMode(mode) => {
                self.default_object_mode = mode;
            }
            Message::SetObjectMode { node_id, mode } => {
                self.object_modes.insert(node_id.clone(), mode);
                match mode {
                    // absolute modes place an inline object at the cursor
                    LayoutMode::Free | LayoutMode::Anchored => {
                        self.ensure_placement_at_cursor(node_id);
                    }
                    // drops the absolute placement for a Relative object
                    LayoutMode::Relative => {
                        self.free_placements.remove(&node_id);
                        if self.active_free.as_ref() == Some(&node_id) {
                            self.active_free = None;
                        }
                    }
                }
            }
            Message::ToggleSnapping => {
                self.snapping = !self.snapping;
            }
            Message::ColorPickerChanged(cm) => {
                if let Some(mut cp) = self.color_picker {
                    use crate::color_picker::ColorMsg;
                    match cm {
                        ColorMsg::Sv(s, v) => { cp.s = s; cp.v = v; }
                        ColorMsg::Hue(h) => { cp.h = h; }
                        ColorMsg::Alpha(a) => { cp.a = a; }
                    }
                    self.apply_color_picker(&mut cp);
                    self.color_picker = Some(cp);
                }
            }
            Message::CloseColorPicker => {
                self.color_picker = None;
            }
            Message::OverlayClickCatch => {}
        }
    }
}

fn expand_regex_replacement(pattern: &str, matched_text: &str, replacement: &str) -> String {
    let Ok(re) = regex::Regex::new(pattern) else { return replacement.to_string() };
    let Some(caps) = re.captures(matched_text) else { return replacement.to_string() };
    let mut result = String::new();
    let bytes = replacement.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'0' {
                result.push_str(caps.get(0).map(|m| m.as_str()).unwrap_or(""));
                i += 2;
            } else if bytes[i + 1].is_ascii_digit() {
                let idx = (bytes[i + 1] - b'0') as usize;
                result.push_str(caps.get(idx).map(|m| m.as_str()).unwrap_or(""));
                i += 2;
            } else {
                result.push('$');
                i += 1;
            }
        } else {
            result.push(bytes[i] as char);
            i += 1;
        }
    }
    result
}
