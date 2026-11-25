use crate::macros::{Macro, Mode};
use crate::text_widget::Position;

use super::pattern::Pattern;
use super::placement::{Placement, Row};
use super::text_ops::position_for_byte;
use super::{Message, RenderMode, ShellAction};

fn byte_at(text: &str, at: Position) -> usize {
    let line_start = text.split_inclusive('\n').take(at.line).map(str::len).sum::<usize>();
    let line_len = text[line_start.min(text.len())..].split('\n').next().map_or(0, str::len);
    (line_start + at.column.min(line_len)).min(text.len())
}

fn line_range(text: &str, line: usize) -> std::ops::Range<usize> {
    let start = text.split_inclusive('\n').take(line).map(str::len).sum::<usize>().min(text.len());
    let end = text[start..].find('\n').map_or(text.len(), |newline| start + newline + 1);
    start..end
}

fn next_match(found: &[std::ops::Range<usize>], from: usize, back: bool) -> Option<usize> {
    let starts = found.iter().map(|range| range.start);
    match back {
        false => starts.clone().find(|&start| start > from).or_else(|| starts.clone().next()),
        true => starts.clone().rev().find(|&start| start < from).or_else(|| starts.clone().next_back()),
    }
}

impl super::EditorState {
    pub fn run_macro(&mut self, ran: Macro) -> Result<(), String> {
        let ran = self.run_one_macro(ran);
        self.follow_the_searches();
        ran
    }

    fn run_one_macro(&mut self, ran: Macro) -> Result<(), String> {
        match ran {
            Macro::Terminal(_) | Macro::Files => unreachable!("the panels run their own macros"),
            Macro::Mode(Mode::Editor) => self.update(Message::SetRenderMode(RenderMode::Editor)),
            Macro::Mode(Mode::Live) => self.update(Message::SetRenderMode(RenderMode::Live)),
            Macro::Mode(Mode::View) => self.update(Message::SetRenderMode(RenderMode::View)),
            Macro::Mode(Mode::SourceView) => self.update(Message::SetSourceView),
            Macro::Search { back, pattern } => {
                self.vim_search = Some((pattern, back));
                self.forget_the_vim_search();
                self.vim_shown = true;
                return self.jump_to_match(false);
            }
            Macro::Match { back } => {
                self.vim_shown = true;
                return self.jump_to_match(back);
            }
            Macro::ClearSearch => self.vim_shown = false,
            Macro::Top => self.go_to_byte(0),
            Macro::Bottom => {
                let end = self.get_clean_text().len();
                self.go_to_byte(end);
            }
            Macro::Line(line) => {
                let text = self.get_clean_text();
                let lines = text.split('\n').count();
                if line > lines {
                    return Err(format!("There is no line {line}; the last is {lines}."));
                }
                self.go_to_byte(line_range(&text, line - 1).start);
            }
            Macro::Save => self.update(Message::Shell(ShellAction::Save)),
            Macro::Undo => self.update(Message::Undo),
            Macro::CopyLine => {
                let (text, line) = self.text_and_line()?;
                self.macro_paste = Some(line_with_newline(&text[line_range(&text, line)]));
            }
            Macro::CutLine => {
                self.refuse_in_view()?;
                let (text, line) = self.text_and_line()?;
                let range = line_range(&text, line);
                self.macro_paste = Some(line_with_newline(&text[range.clone()]));
                let mut cut = text.clone();
                cut.replace_range(range.clone(), "");
                self.rewrite(&cut, range.start.min(cut.len()));
            }
            Macro::PutLine => {
                self.refuse_in_view()?;
                let pasted = self.macro_paste.clone().ok_or(String::from("Nothing has been cut or copied with dd or yy yet."))?;
                let (text, line) = self.text_and_line()?;
                let below = line_range(&text, line).end;
                let mut put = text.clone();
                let at = match below == text.len() && !text.ends_with('\n') {
                    true => {
                        put.push('\n');
                        put.len()
                    }
                    false => below,
                };
                put.insert_str(at, &pasted);
                self.rewrite(&put, at);
            }
        }
        Ok(())
    }

    fn refuse_in_view(&self) -> Result<(), String> {
        match self.reads_only() {
            true => Err(String::from("View mode does not change the text.")),
            false => Ok(()),
        }
    }

    fn text_and_line(&self) -> Result<(String, usize), String> {
        let (_, caret) = self.cursor_ends().ok_or(String::from("There is no cursor in a line of text here."))?;
        Ok((self.get_clean_text(), caret.line))
    }

    fn rewrite(&mut self, text: &str, cursor: usize) {
        self.push_undo_snapshot();
        self.redo_stack.clear();
        self.set_text(text);
        self.run_eval();
        self.go_to_byte(cursor);
    }

    fn go_to_byte(&mut self, byte: usize) {
        let text = self.get_clean_text();
        let at = position_for_byte(&text, byte.min(text.len()));
        self.select_global(at, at, self.render_mode == RenderMode::Live);
        self.viewing.placement = Some(Placement::Line { line: at.line, at: Row::Third });
    }

    fn jump_to_match(&mut self, reverse: bool) -> Result<(), String> {
        let (pattern, back) = self.vim_search.clone().ok_or(String::from("Search with / or ? first."))?;
        let text = self.get_clean_text();
        let found = Pattern::searched(&pattern)?.found(&text);
        let from = self.cursor_ends().map_or(0, |(anchor, caret)| byte_at(&text, earlier(anchor, caret)));
        let start = next_match(&found, from, back != reverse).ok_or(format!("Pattern not found: {pattern}"))?;
        let end = found.iter().find(|range| range.start == start).map_or(start, |range| range.end);
        let (from, to) = (position_for_byte(&text, start), position_for_byte(&text, end));
        self.select_global(from, to, self.render_mode == RenderMode::Live);
        self.viewing.placement = Some(Placement::Line { line: from.line, at: Row::Third });
        Ok(())
    }
}

fn earlier(a: Position, b: Position) -> Position {
    match (a.line, a.column) <= (b.line, b.column) {
        true => a,
        false => b,
    }
}

fn line_with_newline(line: &str) -> String {
    match line.ends_with('\n') {
        true => line.to_string(),
        false => format!("{line}\n"),
    }
}

fn picks(from: usize, back: bool, wanted: usize) -> Result<(), String> {
    let got = next_match(&[2..3, 7..8, 12..13], from, back);
    match got == Some(wanted) {
        true => Ok(()),
        false => Err(format!("searching {} from byte {from} among matches at 2, 7 and 12 went to {got:?}, wanted {wanted}", if back { "back" } else { "forward" })),
    }
}

#[sapling::seed(editor::vim::next_match)]
fn a_search_moves_to_the_next_match_past_the_cursor_and_wraps_at_the_end() -> Result<(), String> {
    picks(2, false, 7)?;
    picks(12, false, 2)?;
    picks(7, true, 2)?;
    picks(2, true, 12)
}

#[sapling::breaks(a_search_moves_to_the_next_match_past_the_cursor_and_wraps_at_the_end)]
fn a_search_never_stays_on_the_match_under_the_cursor() -> Result<(), String> {
    picks(7, false, 7)
}

fn lines_of(text: &str, line: usize, wanted: &str) -> Result<(), String> {
    let got = &text[line_range(text, line)];
    match got == wanted {
        true => Ok(()),
        false => Err(format!("line {line} of {text:?} came out as {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(editor::vim::line_range)]
fn a_line_is_taken_with_its_newline_and_the_last_without_one() -> Result<(), String> {
    lines_of("ab\ncd\nef", 1, "cd\n")?;
    lines_of("ab\ncd\nef", 2, "ef")
}

#[sapling::breaks(a_line_is_taken_with_its_newline_and_the_last_without_one)]
fn a_line_never_reaches_into_the_next() -> Result<(), String> {
    lines_of("ab\ncd\nef", 1, "cd\ne")
}
