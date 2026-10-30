use std::ops::Range;
use std::sync::Arc;

use crate::blocks;
use crate::text_block::TextBlock;
use crate::text_widget::{self, Motion};

use super::styles::{clear_styles, TextEdit};
use super::types::EditKind;
use super::RenderMode;

impl super::EditorState {
    pub fn set_text(&mut self, text: &str) {
        let current = self.get_clean_text();
        if current != text {
            self.push_undo_snapshot();
            self.last_edit_kind = EditKind::Other;
        }
        self.replace_text_no_undo(text);
    }

    /// replaces all text without pushing an undo snapshot
    pub(super) fn replace_text_no_undo(&mut self, text: &str) {
        self.resolve_lang(text);
        if self.render_mode == RenderMode::Editor {
            let lang = self.lang_str();
            self.clear_blocks();
            self.push_block(Box::new(TextBlock::new(blocks::next_id(), text, 0, lang)));
            self.recount_block_lines();
            self.set_focused_block(0);
            self.refresh_text_caches();
            return;
        }
        let lang = self.lang_str();
        if self.layout.is_empty() {
            self.replace_blocks(blocks::parse_blocks(text, &lang));
        } else {
            let mut block_vec = self.registry_to_vec();
            blocks::reparse_incremental(&mut block_vec, text, &lang);
            self.replace_blocks(block_vec);
        }
        if self.focused_block >= self.block_count() {
            self.set_focused_block(0);
        }
        self.reparse();
    }

    pub(super) fn toggle_wrap(&mut self, open: &str, close: &str) {
        let text = self.content().text();
        let Some(selected) = self.selection_byte_range(&text) else {
            let s = format!("{open}{close}");
            self.content_mut().perform(text_widget::Action::Edit(
                text_widget::Edit::Paste(Arc::new(s)),
            ));
            for _ in 0..close.chars().count() {
                self.content_mut().perform(text_widget::Action::Move(Motion::Left));
            }
            self.reparse();
            return;
        };

        self.apply_text_edit(&text, wrap_edit(&text, selected, open, close));
    }

    pub(super) fn toggle_style(&mut self, style: super::styles::Style) {
        let (open, close) = style.markers();
        self.toggle_wrap(open, close);
    }

    pub(super) fn clear_style(&mut self) {
        let text = self.content().text();
        let selected = self.selection_byte_range(&text).unwrap_or_else(|| {
            let line = self.content().cursor().position.line;
            let start = byte_offset_for_cursor(&text, &text_widget::Position { line, column: 0 });
            let end = text[start..].find('\n').map_or(text.len(), |newline| start + newline);
            start..end
        });
        let edit = clear_styles(&text, selected);
        if text[edit.replaced.clone()] == edit.replacement {
            return;
        }
        self.push_undo_snapshot();
        self.redo_stack.clear();
        self.apply_text_edit(&text, edit);
        self.last_edit = std::time::Instant::now();
        if self.render_mode == RenderMode::Live {
            self.eval_dirty = true;
        }
    }

    fn apply_text_edit(&mut self, text: &str, edit: TextEdit) {
        self.select_bytes(text, edit.replaced);
        self.content_mut().perform(text_widget::Action::Edit(
            text_widget::Edit::Paste(Arc::new(edit.replacement)),
        ));
        let edited = self.content().text();
        self.select_bytes(&edited, edit.selected);
        self.reparse();
    }

    fn select_bytes(&mut self, text: &str, range: Range<usize>) {
        self.safe_move_to(text_widget::Cursor {
            position: position_for_byte(text, range.end),
            selection: (!range.is_empty()).then(|| position_for_byte(text, range.start)),
        });
    }

    /// returns the byte range of the current selection, or None
    pub(super) fn selection_byte_range(&self, text: &str) -> Option<Range<usize>> {
        let selected = self.content().selection()?;
        let cursor = self.content().cursor();
        let caret = byte_offset_for_cursor(text, &cursor.position);
        let anchor = cursor
            .selection
            .map_or(caret, |position| byte_offset_for_cursor(text, &position));
        let between = anchor.min(caret)..anchor.max(caret);
        if text.get(between.clone()) == Some(selected.as_str()) {
            return Some(between);
        }
        let len = selected.len();
        (caret.saturating_sub(len)..=caret)
            .find(|&start| text.get(start..start + len) == Some(selected.as_str()))
            .map(|start| start..start + len)
    }

    /// inserts paired delimiters and places the caret between them
    pub(super) fn auto_pair(&mut self, open: &str, close: &str) {
        let combined = format!("{open}{close}");
        self.content_mut().perform(text_widget::Action::Edit(
            text_widget::Edit::Paste(Arc::new(combined)),
        ));
        for _ in 0..close.chars().count() {
            self.content_mut().perform(text_widget::Action::Move(Motion::Left));
        }
    }

    /// toggles the blockquote prefix on the current line
    pub(super) fn toggle_blockquote(&mut self) {
        let text = self.content().text();
        let cursor = self.content().cursor();
        let start = byte_offset_for_cursor(&text, &text_widget::Position { line: cursor.position.line, column: 0 });
        let end = text[start..].find('\n').map_or(text.len(), |newline| start + newline);
        let line = &text[start..end];
        let replacement = match line.strip_prefix("> ") {
            Some(rest) => rest.to_string(),
            None => format!("> {line}"),
        };
        let grown = replacement.len() as isize - line.len() as isize;
        let moved = |byte: usize| match byte {
            byte if byte < start => byte,
            byte if byte <= end => (byte as isize + grown).clamp(start as isize, (start + replacement.len()) as isize) as usize,
            byte => (byte as isize + grown) as usize,
        };
        let caret = moved(byte_offset_for_cursor(&text, &cursor.position));
        let anchor = cursor.selection.map_or(caret, |position| moved(byte_offset_for_cursor(&text, &position)));
        self.apply_text_edit(&text, TextEdit { replaced: start..end, replacement, selected: anchor.min(caret)..anchor.max(caret) });
    }

    /// incremental scope-exit and newline-sandwich placement
    pub(super) fn fix_up(&mut self) {
        let text = self.content().text();
        let cursor = self.content().cursor();
        let pos = byte_offset_for_cursor(&text, &cursor.position);
        if let Some(close) = innermost_unclosed_delim(&text[..pos]) {
            self.content_mut().perform(text_widget::Action::Edit(
                text_widget::Edit::Paste(Arc::new(close.to_string())),
            ));
            return;
        }
        if let Some(jump_to) = next_closing_delim_after(&text, pos) {
            let target = line_col_for_byte(&text, jump_to + 1);
            self.content_mut().perform(text_widget::Action::Move(Motion::DocumentStart));
            for _ in 0..target.0 {
                self.content_mut().perform(text_widget::Action::Move(Motion::Down));
            }
            self.content_mut().perform(text_widget::Action::Move(Motion::Home));
            for _ in 0..target.1 {
                self.content_mut().perform(text_widget::Action::Move(Motion::Right));
            }
            return;
        }
        self.ensure_newline_sandwich();
    }

    /// places the cursor on a blank line with one line of padding above and below
    pub(super) fn ensure_newline_sandwich(&mut self) {
        let text = self.content().text();
        let cursor = self.content().cursor();
        let pos = byte_offset_for_cursor(&text, &cursor.position);
        let mut left = pos;
        while left > 0 {
            let c = text[..left].chars().next_back().unwrap();
            if c == '\n' || c.is_whitespace() { left -= c.len_utf8(); } else { break; }
        }
        let mut right = pos;
        while right < text.len() {
            let c = text[right..].chars().next().unwrap();
            if c == '\n' || c.is_whitespace() { right += c.len_utf8(); } else { break; }
        }
        let prefix = if left == 0 { String::new() } else { "\n\n".to_string() };
        let suffix = if right == text.len() { String::new() } else { "\n\n".to_string() };
        let middle = "\n";
        let new_text = format!("{}{}{}{}{}",
            &text[..left], prefix, middle, suffix, &text[right..]);
        let cursor_byte = left + prefix.len() + middle.len();
        self.content_mut().perform(text_widget::Action::Move(Motion::DocumentStart));
        self.content_mut().perform(text_widget::Action::Select(Motion::DocumentEnd));
        self.content_mut().perform(text_widget::Action::Edit(
            text_widget::Edit::Paste(Arc::new(new_text.clone())),
        ));
        let target = line_col_for_byte(&new_text, cursor_byte);
        self.content_mut().perform(text_widget::Action::Move(Motion::DocumentStart));
        for _ in 0..target.0 {
            self.content_mut().perform(text_widget::Action::Move(Motion::Down));
        }
        self.content_mut().perform(text_widget::Action::Move(Motion::Home));
        for _ in 0..target.1 {
            self.content_mut().perform(text_widget::Action::Move(Motion::Right));
        }
        self.reparse();
    }
}

pub(super) fn leading_whitespace(line: &str) -> &str {
    let end = line.len() - line.trim_start().len();
    &line[..end]
}

/// counts consecutive trailing occurrences of a char in the string
pub(super) fn count_trailing_char(s: &str, c: char) -> usize {
    s.chars().rev().take_while(|&x| x == c).count()
}

/// counts consecutive leading occurrences of a char in the string
pub(super) fn count_leading_char(s: &str, c: char) -> usize {
    s.chars().take_while(|&x| x == c).count()
}

/// converts a line/column position to a byte offset
pub(super) fn byte_offset_for_cursor(text: &str, pos: &text_widget::Position) -> usize {
    let mut line_start = 0usize;
    for (line_idx, line) in text.split_inclusive('\n').enumerate() {
        if line_idx == pos.line {
            return line_start + pos.column.min(line.trim_end_matches('\n').len());
        }
        line_start += line.len();
    }
    text.len()
}

pub(super) fn position_for_byte(text: &str, byte: usize) -> text_widget::Position {
    let before = &text[..byte];
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    text_widget::Position {
        line: before.matches('\n').count(),
        column: byte - line_start,
    }
}

fn wrap_edit(text: &str, selected: Range<usize>, open: &str, close: &str) -> TextEdit {
    let word = &text[selected.clone()];
    let before = &text[..selected.start];
    let after = &text[selected.end..];
    if word.len() >= open.len() + close.len() && word.starts_with(open) && word.ends_with(close) {
        let inner = &word[open.len()..word.len() - close.len()];
        return TextEdit {
            replaced: selected.clone(),
            replacement: inner.to_string(),
            selected: selected.start..selected.start + inner.len(),
        };
    }
    if already_wrapped(before, after, open, close) {
        let from = selected.start - open.len();
        return TextEdit {
            replaced: from..selected.end + close.len(),
            replacement: word.to_string(),
            selected: from..from + word.len(),
        };
    }
    let from = selected.start + open.len();
    TextEdit {
        replacement: format!("{open}{word}{close}"),
        selected: from..from + word.len(),
        replaced: selected,
    }
}

fn already_wrapped(before: &str, after: &str, open: &str, close: &str) -> bool {
    let star_marker = open.chars().all(|c| c == '*') && close == open;
    if !star_marker {
        return before.ends_with(open) && after.starts_with(close);
    }
    let run = count_trailing_char(before, '*').min(count_leading_char(after, '*'));
    match open.len() {
        2 => run >= 2,
        1 => !run.is_multiple_of(2),
        n => run >= n,
    }
}

/// converts a byte offset to a line/column position
pub(super) fn line_col_for_byte(text: &str, byte: usize) -> (usize, usize) {
    let mut acc = 0usize;
    for (line_idx, line) in text.split_inclusive('\n').enumerate() {
        if byte < acc + line.len() {
            let local = &line[..byte - acc];
            return (line_idx, local.chars().count());
        }
        acc += line.len();
    }
    let last_line = text.lines().count().saturating_sub(1);
    (last_line, text.lines().last().map(|l| l.chars().count()).unwrap_or(0))
}

/// returns the innermost unclosed delimiter from a left-to-right stack walk
pub(super) fn innermost_unclosed_delim(text: &str) -> Option<char> {
    let mut stack: Vec<char> = Vec::new();
    for c in text.chars() {
        match c {
            '(' => stack.push(')'),
            '[' => stack.push(']'),
            '{' => stack.push('}'),
            ')' | ']' | '}' if stack.last() == Some(&c) => {
                stack.pop();
            }
            _ => {}
        }
    }
    stack.last().copied()
}

/// returns the byte offset of the next outer scope's closing delimiter
pub(super) fn next_closing_delim_after(text: &str, pos: usize) -> Option<usize> {
    let mut depth: i32 = 0;
    let bytes = text.as_bytes();
    for (i, byte) in bytes.iter().enumerate().skip(pos) {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 { return Some(i); }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod formatting {
    use super::*;
    use crate::editor::{EditorState, Message};

    fn with_selected(source: &str, from_char: usize, chars: usize) -> EditorState {
        let mut ed = EditorState::new();
        ed.load_doc(source);
        ed.content_mut().perform(text_widget::Action::Move(Motion::DocumentStart));
        for _ in 0..from_char {
            ed.content_mut().perform(text_widget::Action::Move(Motion::Right));
        }
        for _ in 0..chars {
            ed.content_mut().perform(text_widget::Action::Select(Motion::Right));
        }
        ed
    }

    fn pressing(mut ed: EditorState, presses: Vec<Message>) -> String {
        for press in presses {
            ed.update(press);
        }
        let text = ed.content().text();
        let cursor = ed.content().cursor();
        let at = |p: text_widget::Position| {
            text.split('\n').take(p.line).map(|line| line.len() + 1).sum::<usize>() + p.column
        };
        let caret = at(cursor.position);
        let anchor = cursor.selection.map_or(caret, at);
        let (from, to) = (anchor.min(caret), anchor.max(caret));
        format!("{}[{}]{}", &text[..from], &text[from..to], &text[to..])
    }

    fn is(got: String, wanted: &str, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[test]
    fn a_formatted_word_stays_selected_inside_its_markers() {
        is(
            pressing(with_selected("run café run fast", 9, 3), vec![Message::ToggleBold]),
            "run café **[run]** fast",
            "Cmd+B on the second run, after a multibyte é",
        )
        .expect("the selected word is the one wrapped, and it is selected again");

        is(
            pressing(with_selected("run café run fast", 0, 3), vec![Message::ToggleBold]),
            "**[run]** café run fast",
            "Cmd+B on the first run",
        )
        .expect("selecting the other run wraps that one instead");
    }

    #[test]
    fn clear_style_takes_the_styles_off_the_selection_or_else_the_line() {
        is(
            pressing(with_selected("**bold and more**", 7, 3), vec![Message::ClearStyle]),
            "**bold** [and] **more**",
            "Clear Style with the middle word of a bold phrase selected",
        )
        .expect("the selected word loses bold and stays selected");

        is(
            pressing(with_selected("**bold and more**", 7, 0), vec![Message::ClearStyle]),
            "[bold and more]",
            "Clear Style with nothing selected",
        )
        .expect("with nothing selected the whole line is cleared and selected");
    }

    #[test]
    fn formatting_commands_toggle_in_succession() {
        is(
            pressing(
                with_selected("spore run", 6, 3),
                vec![Message::ToggleBold, Message::ToggleItalic, Message::ToggleBold],
            ),
            "spore *[run]*",
            "Cmd+B, Cmd+I, then Cmd+B on run",
        )
        .expect("bold comes off a bold italic word and leaves it italic and selected");

        is(
            pressing(
                with_selected("spore run", 6, 3),
                vec![Message::ToggleBold, Message::ToggleItalic, Message::ToggleItalic],
            ),
            "spore **[run]**",
            "Cmd+B, Cmd+I, then Cmd+I on run",
        )
        .expect("italic comes off instead and leaves it bold and selected");

        is(
            pressing(
                with_selected("spore run", 6, 3),
                vec![Message::ToggleBold, Message::ToggleUnderline, Message::ToggleUnderline],
            ),
            "spore **[run]**",
            "Cmd+B, Cmd+U, then Cmd+U on run",
        )
        .expect("underline comes off and leaves it bold and selected");
    }
}
