use super::placement::{Placement, Row};
use super::text_ops::position_for_byte;

impl super::EditorState {
    pub(super) fn update_find_matches(&mut self) {
        self.find.matches.clear();
        self.find.current = 0;
        self.find.regex_error = None;
        if self.find.query.is_empty() {
            return;
        }
        let text = self.get_clean_text();
        if self.find.regex_mode {
            self.update_find_matches_regex(&text);
        } else {
            self.update_find_matches_plain(&text);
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
        let re = match regex::Regex::new(&self.find.query) {
            Ok(r) => r,
            Err(e) => {
                self.find.regex_error = Some(format!("{}", e));
                return;
            }
        };
        let line_starts: Vec<(usize, usize)> = {
            let mut starts = vec![(0usize, 0usize)];
            let mut ln = 0usize;
            for (i, ch) in text.char_indices() {
                if ch == '\n' {
                    ln += 1;
                    starts.push((ln, i + 1));
                }
            }
            starts
        };

        for m in re.find_iter(text) {
            let byte_start = m.start();
            let byte_end = m.end();
            let (line, line_start) = line_starts
                .iter()
                .rev()
                .find(|(_, bs)| *bs <= byte_start)
                .copied()
                .unwrap_or((0, 0));
            let col = text[line_start..byte_start].chars().count();
            self.find.matches.push(FindMatch {
                line, col, byte_start, byte_end,
            });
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
