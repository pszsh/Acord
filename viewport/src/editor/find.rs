use crate::text_widget::{Cursor, Position};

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
        let query_lower = self.find.query.to_lowercase();
        let text_lower = text.to_lowercase();

        let mut line = 0usize;
        let mut col = 0usize;

        for (i, ch) in text_lower.char_indices() {
            if ch == '\n' {
                line += 1;
                col = 0;
                continue;
            }
            if text_lower[i..].starts_with(&query_lower) {
                let byte_end = text.char_indices()
                    .skip_while(|(bi, _)| *bi < i)
                    .skip(query_lower.chars().count())
                    .map(|(bi, _)| bi)
                    .next()
                    .unwrap_or(text.len());
                self.find.matches.push(FindMatch {
                    line, col, byte_start: i, byte_end,
                });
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
        let idx = self.find.current.min(self.find.matches.len() - 1);
        let m = &self.find.matches[idx];
        self.safe_move_to(Cursor {
            position: Position { line: m.line, column: m.col },
            selection: None,
        });
    }
}
