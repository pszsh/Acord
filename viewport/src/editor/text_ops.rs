use std::sync::Arc;

use crate::blocks;
use crate::text_block::TextBlock;
use crate::text_widget::{self, Motion};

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
        if self.render_mode == RenderMode::Editor {
            let lang = self.lang_str();
            self.clear_blocks();
            self.push_block(Box::new(TextBlock::new(blocks::next_id(), text, 0, lang)));
            self.recount_block_lines();
            self.set_focused_block(0);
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
        self.scroll_offset = 0.0;
        self.reparse();
    }

    pub(super) fn toggle_wrap(&mut self, open: &str, close: &str) {
        let text = self.content().text();
        let cursor = self.content().cursor();
        let pos = byte_offset_for_cursor(&text, &cursor.position);
        let (start, end) = match self.selection_byte_range(&text, pos) {
            Some(range) => range,
            None => {
                let s = format!("{open}{close}");
                self.content_mut().perform(text_widget::Action::Edit(
                    text_widget::Edit::Paste(Arc::new(s)),
                ));
                for _ in 0..close.chars().count() {
                    self.content_mut().perform(text_widget::Action::Move(Motion::Left));
                }
                self.reparse();
                return;
            }
        };

        let selected = &text[start..end];
        let before = &text[..start];
        let after = &text[end..];

        let star_marker = open.chars().all(|c| c == '*') && close == open;
        if star_marker {
            let mlen = open.len();
            if selected.starts_with(open) && selected.ends_with(close) && selected.len() >= mlen * 2 {
                let inner = &selected[mlen..selected.len() - mlen];
                self.content_mut().perform(text_widget::Action::Edit(
                    text_widget::Edit::Paste(Arc::new(inner.to_string())),
                ));
                self.reparse();
                return;
            }
            let outer = count_trailing_char(before, '*').min(count_leading_char(after, '*'));
            let should_unwrap = match mlen {
                2 => outer >= 2 && outer % 2 == 0, // bold
                1 => outer >= 1 && outer % 2 == 1, // italic
                _ => outer >= mlen,
            };
            if should_unwrap {
                self.replace_range(start - mlen, end + mlen, selected);
                return;
            }
        } else {
            let olen = open.len();
            let clen = close.len();
            if selected.starts_with(open) && selected.ends_with(close) && selected.len() >= olen + clen {
                let inner = &selected[olen..selected.len() - clen];
                self.content_mut().perform(text_widget::Action::Edit(
                    text_widget::Edit::Paste(Arc::new(inner.to_string())),
                ));
                self.reparse();
                return;
            }
            if before.ends_with(open) && after.starts_with(close) {
                self.replace_range(start - olen, end + clen, selected);
                return;
            }
        }

        let wrapped = format!("{open}{selected}{close}");
        self.content_mut().perform(text_widget::Action::Edit(
            text_widget::Edit::Paste(Arc::new(wrapped)),
        ));
        self.reparse();
    }

    /// replaces a byte range in the current content with `replacement`
    pub(super) fn replace_range(&mut self, start: usize, end: usize, replacement: &str) {
        let text = self.content().text();
        if start > end || end > text.len() { return; }
        let mut new_text = String::with_capacity(text.len() - (end - start) + replacement.len());
        new_text.push_str(&text[..start]);
        new_text.push_str(replacement);
        new_text.push_str(&text[end..]);
        let cursor_byte = start + replacement.len();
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

    /// returns the byte range of the current selection, or None
    pub(super) fn selection_byte_range(&self, text: &str, _cursor_pos: usize) -> Option<(usize, usize)> {
        let sel = self.content().selection()?;
        let cursor = self.content().cursor();
        let cursor_byte = byte_offset_for_cursor(text, &cursor.position);
        let len = sel.len();
        if cursor_byte >= len && &text[cursor_byte - len..cursor_byte] == sel.as_str() {
            return Some((cursor_byte - len, cursor_byte));
        }
        if cursor_byte + len <= text.len() && &text[cursor_byte..cursor_byte + len] == sel.as_str() {
            return Some((cursor_byte, cursor_byte + len));
        }
        text.find(sel.as_str()).map(|s| (s, s + len))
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

    /// toggles the `> ` blockquote prefix on the current line
    pub(super) fn toggle_blockquote(&mut self) {
        let text = self.content().text();
        let cursor = self.content().cursor();
        let lines: Vec<&str> = text.lines().collect();
        let cur_line = cursor.position.line.min(lines.len().saturating_sub(1));
        if cur_line >= lines.len() { return; }
        let line = lines[cur_line];
        let mut new_lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        if let Some(rest) = line.strip_prefix("> ") {
            new_lines[cur_line] = rest.to_string();
        } else {
            new_lines[cur_line] = format!("> {line}");
        }
        let new_text = new_lines.join("\n");
        self.content_mut().perform(text_widget::Action::Move(Motion::DocumentStart));
        self.content_mut().perform(text_widget::Action::Select(Motion::DocumentEnd));
        self.content_mut().perform(text_widget::Action::Edit(
            text_widget::Edit::Paste(Arc::new(new_text)),
        ));
        self.reparse();
    }

    /// incremental scope-exit and newline-sandwich placement
    pub(super) fn fix_up(&mut self) {
        let text = self.content().text();
        let cursor = self.content().cursor();
        let pos = byte_offset_for_cursor(&text, &cursor.position);
        // 1. Innermost unclosed delimiter? Close it.
        if let Some(close) = innermost_unclosed_delim(&text[..pos]) {
            self.content_mut().perform(text_widget::Action::Edit(
                text_widget::Edit::Paste(Arc::new(close.to_string())),
            ));
            return;
        }
        // 2. Forward to the next outer scope's closing delimiter and step past it.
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
        // 3. At block scope: ensure newline sandwich.
        self.ensure_newline_sandwich();
    }

    /// places the cursor on its own line with one blank line of padding above and below
    pub(super) fn ensure_newline_sandwich(&mut self) {
        let text = self.content().text();
        let cursor = self.content().cursor();
        let pos = byte_offset_for_cursor(&text, &cursor.position);
        let mut left = pos;
        while left > 0 {
            let c = text[..left].chars().rev().next().unwrap();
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

/// counts consecutive trailing occurrences of `c` in `s`
pub(super) fn count_trailing_char(s: &str, c: char) -> usize {
    s.chars().rev().take_while(|&x| x == c).count()
}

/// counts consecutive leading occurrences of `c` in `s`
pub(super) fn count_leading_char(s: &str, c: char) -> usize {
    s.chars().take_while(|&x| x == c).count()
}

/// converts a line/column position to a byte offset in `text`
pub(super) fn byte_offset_for_cursor(text: &str, pos: &text_widget::Position) -> usize {
    let mut byte = 0usize;
    for (line_idx, line) in text.split_inclusive('\n').enumerate() {
        if line_idx == pos.line {
            for (col_idx, (ci, _)) in line.char_indices().enumerate() {
                if col_idx == pos.column { return byte + ci; }
            }
            return byte + line.trim_end_matches('\n').len();
        }
        byte += line.len();
    }
    text.len()
}

/// inverse of `byte_offset_for_cursor`
pub(super) fn line_col_for_byte(text: &str, byte: usize) -> (usize, usize) {
    let mut acc = 0usize;
    let mut line_idx = 0usize;
    for line in text.split_inclusive('\n') {
        if byte < acc + line.len() {
            let local = &line[..byte - acc];
            return (line_idx, local.chars().count());
        }
        acc += line.len();
        line_idx += 1;
    }
    let last_line = text.lines().count().saturating_sub(1);
    (last_line, text.lines().last().map(|l| l.chars().count()).unwrap_or(0))
}

/// walks `text` left-to-right tracking a delimiter stack
pub(super) fn innermost_unclosed_delim(text: &str) -> Option<char> {
    let mut stack: Vec<char> = Vec::new();
    for c in text.chars() {
        match c {
            '(' => stack.push(')'),
            '[' => stack.push(']'),
            '{' => stack.push('}'),
            ')' | ']' | '}' => {
                if stack.last() == Some(&c) { stack.pop(); }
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
    for i in pos..bytes.len() {
        match bytes[i] {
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
