use super::placement::{Placement, Row};
use super::text_ops::position_for_byte;
use crate::palette::Tint;
use crate::text_widget::Found;

fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn found_on_lines(block: &str, offset: usize, painted: &[(std::ops::Range<usize>, Tint)]) -> Vec<Found> {
    let mut lines = Vec::new();
    let mut start = offset;
    for (line, text) in block.split('\n').enumerate() {
        lines.push((line, start, start + text.len()));
        start += text.len() + 1;
    }
    let mut found = Vec::new();
    for (range, tint) in painted {
        let first = lines.partition_point(|&(_, _, line_end)| line_end <= range.start);
        for &(line, line_start, line_end) in lines[first..].iter().take_while(|&&(_, line_start, _)| line_start < range.end) {
            let (from, to) = (range.start.max(line_start), range.end.min(line_end));
            if from < to {
                found.push(Found { line, range: from - line_start..to - line_start, tint: *tint });
            }
        }
    }
    found
}

impl super::EditorState {
    pub(super) fn update_find_matches(&mut self) {
        let text = self.get_clean_text();
        self.search(&text);
        self.find.current = 0;
    }

    pub fn follow_the_searches(&mut self) {
        let showing_vim = self.vim_shown && self.vim_search.is_some();
        if !self.find.visible && !showing_vim {
            self.found.clear();
            return;
        }
        let text = self.get_clean_text();
        if self.find.visible {
            self.follow_the_text(&text);
        }
        if showing_vim {
            self.follow_the_vim_search(&text);
        }
        self.found = self.found_in_blocks();
    }

    fn follow_the_text(&mut self, text: &str) {
        if self.find.searched == Some(text_hash(text)) {
            return;
        }
        let kept = self.find.current;
        self.search(text);
        self.find.current = kept.min(self.find.matches.len().saturating_sub(1));
    }

    fn follow_the_vim_search(&mut self, text: &str) {
        let Some((pattern, _)) = &self.vim_search else { return };
        if self.vim_searched == Some(text_hash(text)) {
            return;
        }
        self.vim_found = match super::pattern::Pattern::searched(pattern) {
            Ok(pattern) => pattern.found(text),
            Err(_) => Vec::new(),
        };
        self.vim_searched = Some(text_hash(text));
    }

    pub(super) fn forget_the_vim_search(&mut self) {
        self.vim_searched = None;
    }

    fn found_in_blocks(&self) -> std::collections::HashMap<crate::selection::BlockId, Vec<Found>> {
        let mut painted: Vec<(std::ops::Range<usize>, Tint)> = Vec::new();
        if self.find.visible {
            painted.extend(self.find.matches.iter().map(|found| (found.byte_start..found.byte_end, self.settings_view.find_highlight)));
        }
        if self.vim_shown {
            painted.extend(self.vim_found.iter().map(|range| (range.clone(), self.settings_view.search_highlight)));
        }
        let mut offset = 0;
        let mut by_block = std::collections::HashMap::new();
        for (id, block) in self.text_parts() {
            let found = found_on_lines(&block, offset, &painted);
            if !found.is_empty() {
                by_block.insert(id, found);
            }
            offset += block.len() + 1;
        }
        by_block
    }

    fn search(&mut self, text: &str) {
        self.find.matches.clear();
        self.find.regex_error = None;
        self.find.searched = Some(text_hash(text));
        if self.find.query.is_empty() {
            return;
        }
        if self.find.regex_mode {
            self.update_find_matches_regex(text);
        } else {
            self.update_find_matches_plain(text);
        }
    }

    fn update_find_matches_plain(&mut self, text: &str) {
        use super::types::FindMatch;
        let query: Vec<char> = self.find.query.chars().flat_map(char::to_lowercase).collect();
        let folded: Vec<(usize, char)> = text.char_indices().flat_map(|(at, ch)| ch.to_lowercase().map(move |low| (at, low))).collect();

        let mut line = 0usize;
        let mut col = 0usize;

        for (k, &(at, ch)) in folded.iter().enumerate() {
            if k > 0 && folded[k - 1].0 == at {
                continue;
            }
            if ch == '\n' {
                line += 1;
                col = 0;
                continue;
            }
            let rest = &folded[k..];
            if rest.len() >= query.len() && rest[..query.len()].iter().map(|&(_, c)| c).eq(query.iter().copied()) {
                let last = rest[query.len() - 1].0;
                let byte_end = rest[query.len()..].iter().map(|&(next, _)| next).find(|&next| next > last).unwrap_or(text.len());
                self.find.matches.push(FindMatch { line, col, byte_start: at, byte_end });
            }
            col += 1;
        }
    }

    fn update_find_matches_regex(&mut self, text: &str) {
        use super::types::FindMatch;
        let pattern = match super::pattern::Pattern::written(&self.find.query, self.find.flags) {
            Ok(pattern) => pattern,
            Err(why) => {
                self.find.regex_error = Some(why);
                return;
            }
        };
        let mut line = 0;
        let mut line_start = 0;
        let mut scanned = 0;
        for range in pattern.found(text) {
            for (at, ch) in text[scanned..range.start].char_indices() {
                if ch == '\n' {
                    line += 1;
                    line_start = scanned + at + 1;
                }
            }
            scanned = range.start;
            let col = text[line_start..range.start].chars().count();
            self.find.matches.push(FindMatch { line, col, byte_start: range.start, byte_end: range.end });
        }
    }

    pub(super) fn find_replacement(&self, text: &str, at: usize) -> String {
        match self.find.regex_mode {
            true => super::pattern::Pattern::written(&self.find.query, self.find.flags)
                .map(|pattern| pattern.replacement(text, at, &self.find.replacement))
                .unwrap_or_else(|_| self.find.replacement.clone()),
            false => self.find.replacement.clone(),
        }
    }

    pub(super) fn refind(&mut self) {
        self.update_find_matches();
        if !self.find.matches.is_empty() {
            self.find.current = 0;
            self.navigate_to_match();
        }
    }

    pub(super) fn navigate_to_match(&mut self) {
        if self.find.matches.is_empty() {
            return;
        }
        let found = &self.find.matches[self.find.current.min(self.find.matches.len() - 1)];
        let (start, end) = (found.byte_start, found.byte_end);
        let text = self.get_clean_text();
        let (from, to) = (position_for_byte(&text, start), position_for_byte(&text, end));
        self.select_global(from, to, false);
        self.viewing.placement = Some(Placement::Line { line: from.line, at: Row::Third });
    }
}

fn matches_after_replacing_all_and_undoing(bar_open: bool) -> usize {
    use super::Message;
    let mut ed = super::EditorState::new();
    ed.set_text("ab ab");
    ed.update(Message::ToggleFind);
    ed.update(Message::FindQueryChanged(String::from("ab")));
    ed.update(Message::ReplaceQueryChanged(String::from("x")));
    ed.update(Message::ReplaceAll);
    ed.find.visible = bar_open;
    ed.update(Message::Undo);
    ed.find.matches.len()
}

fn matches_come_back(bar_open: bool) -> Result<(), String> {
    match matches_after_replacing_all_and_undoing(bar_open) {
        2 => Ok(()),
        got => Err(format!("after replacing both ab in \"ab ab\" and undoing, with the find bar open {bar_open}, it showed {got} matches, wanted 2")),
    }
}

#[sapling::seed(editor::find::text_hash)]
fn undoing_a_replacement_brings_its_matches_back_while_the_find_bar_is_open() -> Result<(), String> {
    matches_come_back(true)
}

#[sapling::breaks(undoing_a_replacement_brings_its_matches_back_while_the_find_bar_is_open)]
fn with_the_find_bar_closed_the_matches_are_left_alone() -> Result<(), String> {
    matches_come_back(false)
}

#[cfg(test)]
mod folding {
    use crate::editor::EditorState;

    fn found(text: &str, query: &str) -> Vec<(usize, usize, usize, usize)> {
        let mut ed = EditorState::new();
        ed.set_text(text);
        ed.find.query = query.to_string();
        ed.update_find_matches();
        ed.find.matches.iter().map(|m| (m.line, m.col, m.byte_start, m.byte_end)).collect()
    }

    #[test]
    fn a_match_beside_a_letter_that_grows_when_lowercased_lies_where_it_is_in_the_text() {
        let text = "\u{130}x\n\u{130}\u{130} ab \u{130}";
        assert_eq!(found(text, "x"), vec![(0, 1, 2, 3)]);
        assert_eq!(found(text, "\u{130}"), vec![(0, 0, 0, 2), (1, 0, 4, 6), (1, 1, 6, 8), (1, 6, 12, 14)]);
        assert_eq!(found("ab\nAB", "b"), vec![(0, 1, 1, 2), (1, 1, 4, 5)]);
    }
}

fn paints(painted: std::ops::Range<usize>, wanted: &[(usize, std::ops::Range<usize>)]) -> Result<(), String> {
    let got: Vec<(usize, std::ops::Range<usize>)> = found_on_lines("ab\ncd", 10, &[(painted.clone(), Tint::Yellow)])
        .into_iter()
        .map(|found| (found.line, found.range))
        .collect();
    match got == wanted {
        true => Ok(()),
        false => Err(format!("a match at bytes {painted:?} of a block holding \"ab\\ncd\" from byte 10 painted {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(editor::find::found_on_lines)]
fn a_match_paints_each_line_it_crosses_in_the_blocks_own_lines() -> Result<(), String> {
    paints(11..14, &[(0, 1..2), (1, 0..1)])?;
    paints(4..9, &[])
}

#[sapling::breaks(a_match_paints_each_line_it_crosses_in_the_blocks_own_lines)]
fn a_match_ending_on_the_line_break_paints_nothing_of_the_next_line() -> Result<(), String> {
    paints(11..13, &[(0, 1..2), (1, 0..1)])
}
