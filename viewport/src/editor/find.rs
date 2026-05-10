use crate::text_widget::{Cursor, Position};

impl super::EditorState {
    pub(super) fn update_find_matches(&mut self) {
        self.find.matches.clear();
        self.find.current = 0;
        if self.find.query.is_empty() {
            return;
        }
        let text = self.get_clean_text();
        let query_lower = self.find.query.to_lowercase();
        let text_lower = text.to_lowercase();

        let mut line = 0usize;
        let mut col = 0usize;
        let mut byte = 0usize;

        for (i, ch) in text_lower.char_indices() {
            while byte < i {
                byte += 1;
            }
            if ch == '\n' {
                line += 1;
                col = 0;
                continue;
            }
            if text_lower[i..].starts_with(&query_lower) {
                self.find.matches.push((line, col));
            }
            col += 1;
        }
    }

    pub(super) fn navigate_to_match(&mut self) {
        if self.find.matches.is_empty() {
            return;
        }
        let idx = self.find.current.min(self.find.matches.len() - 1);
        let (line, col) = self.find.matches[idx];
        self.safe_move_to(Cursor {
            position: Position { line, column: col },
            selection: None,
        });
    }
}
