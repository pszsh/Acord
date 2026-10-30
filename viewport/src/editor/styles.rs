use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Style {
    Bold,
    Italic,
    Strike,
    Underline,
}

pub(super) const STYLES: [Style; 4] = [Style::Bold, Style::Italic, Style::Strike, Style::Underline];

impl Style {
    pub(super) fn markers(self) -> (&'static str, &'static str) {
        match self {
            Style::Bold => ("**", "**"),
            Style::Italic => ("*", "*"),
            Style::Strike => ("~~", "~~"),
            Style::Underline => ("<u>", "</u>"),
        }
    }

    fn bit(self) -> u8 {
        1 << STYLES.iter().position(|style| *style == self).expect("every style is listed")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Toggle(u8),
    Open(u8),
    Close(u8),
}

#[derive(Debug, Clone)]
enum Token {
    Mark { mark: Mark, source: Range<usize> },
    Unit { source: Range<usize> },
}

#[derive(Debug, Clone)]
struct Unit {
    source: Range<usize>,
    styles: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TextEdit {
    pub(super) replaced: Range<usize>,
    pub(super) replacement: String,
    pub(super) selected: Range<usize>,
}

pub(super) fn clear_styles(text: &str, selected: Range<usize>) -> TextEdit {
    let first = text[..selected.start].rfind('\n').map_or(0, |newline| newline + 1);
    let last = text[selected.end..].find('\n').map_or(text.len(), |newline| selected.end + newline);
    let mut replacement = String::new();
    let mut new_selected: Option<Range<usize>> = None;
    let mut line_start = first;
    for line in text[first..last].split('\n') {
        if line_start > first {
            replacement.push('\n');
        }
        let line_end = line_start + line.len();
        let within = selected.start.max(line_start) - line_start..selected.end.min(line_end).max(line_start) - line_start;
        let edit = clear_line(line, within);
        let base = first + replacement.len();
        replacement.push_str(&edit.replacement);
        let here = base + edit.selected.start..base + edit.selected.end;
        new_selected = Some(match new_selected {
            Some(so_far) => so_far.start.min(here.start)..so_far.end.max(here.end),
            None => here,
        });
        line_start = line_end + 1;
    }
    TextEdit { replaced: first..last, replacement, selected: new_selected.unwrap_or(first..first) }
}

fn clear_line(line: &str, selected: Range<usize>) -> TextEdit {
    let tokens = balanced(line, tokenize(line));
    let units = styled_units(&tokens);
    let touched: Vec<usize> = (0..units.len())
        .filter(|&i| units[i].source.start < selected.end && units[i].source.end > selected.start)
        .collect();
    let (Some(&first), Some(&last)) = (touched.first(), touched.last()) else {
        return TextEdit { replaced: 0..line.len(), replacement: line.to_string(), selected };
    };
    let mut from = first;
    let region_start = match units[first].styles {
        0 => units[first].source.start,
        _ => {
            while from > 0 && units[from - 1].styles != 0 {
                from -= 1;
            }
            from.checked_sub(1).map_or(0, |before| units[before].source.end)
        }
    };
    let mut to = last + 1;
    let region_end = match units[last].styles {
        0 => units[last].source.end,
        _ => {
            while to < units.len() && units[to].styles != 0 {
                to += 1;
            }
            units.get(to).map_or(line.len(), |unit| unit.source.start)
        }
    };
    let mut restyled: Vec<Unit> = units[from..to].to_vec();
    for unit in &mut restyled[first - from..=last - from] {
        unit.styles = 0;
    }
    settle_whitespace(line, &mut restyled);
    let (written, cleared) = write_units(line, &restyled, first - from..last - from + 1);
    let mut replacement = String::with_capacity(line.len());
    replacement.push_str(&line[..region_start]);
    replacement.push_str(&written);
    replacement.push_str(&line[region_end..]);
    TextEdit {
        replaced: 0..line.len(),
        replacement,
        selected: region_start + cleared.start..region_start + cleared.end,
    }
}

fn tokenize(line: &str) -> Vec<Token> {
    let bytes = line.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &line[i..];
        let width = rest.chars().next().map_or(1, char::len_utf8);
        let (token, next) = if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_punctuation() {
            (Token::Unit { source: i..i + 2 }, i + 2)
        } else if bytes[i] == b'`' {
            let ticks = rest.bytes().take_while(|b| *b == b'`').count();
            let fence = &rest[..ticks];
            match rest[ticks..].find(fence) {
                Some(close) => (Token::Unit { source: i..i + ticks + close + ticks }, i + ticks + close + ticks),
                None => (Token::Unit { source: i..i + ticks }, i + ticks),
            }
        } else if bytes[i] == b'[' && let Some(end) = link_end(rest) {
            (Token::Unit { source: i..i + end }, i + end)
        } else if rest.starts_with("<u>") {
            (Token::Mark { mark: Mark::Open(Style::Underline.bit()), source: i..i + 3 }, i + 3)
        } else if rest.starts_with("</u>") {
            (Token::Mark { mark: Mark::Close(Style::Underline.bit()), source: i..i + 4 }, i + 4)
        } else if rest.starts_with("~~") {
            (Token::Mark { mark: Mark::Toggle(Style::Strike.bit()), source: i..i + 2 }, i + 2)
        } else if bytes[i] == b'*' {
            let stars = rest.bytes().take_while(|b| *b == b'*').count();
            let before = line[..i].chars().next_back();
            let after = rest[stars..].chars().next();
            let loose = before.is_none_or(char::is_whitespace) && after.is_none_or(char::is_whitespace);
            match (stars, loose) {
                (1, false) => (Token::Mark { mark: Mark::Toggle(Style::Italic.bit()), source: i..i + 1 }, i + 1),
                (2, false) => (Token::Mark { mark: Mark::Toggle(Style::Bold.bit()), source: i..i + 2 }, i + 2),
                (3, false) => (
                    Token::Mark { mark: Mark::Toggle(Style::Bold.bit() | Style::Italic.bit()), source: i..i + 3 },
                    i + 3,
                ),
                _ => (Token::Unit { source: i..i + stars }, i + stars),
            }
        } else {
            (Token::Unit { source: i..i + width }, i + width)
        };
        tokens.push(token);
        i = next;
    }
    tokens
}

fn link_end(rest: &str) -> Option<usize> {
    let close = rest.find("](")?;
    if rest[..close].contains('\n') {
        return None;
    }
    let paren = rest[close + 2..].find(')')?;
    Some(close + 2 + paren + 1)
}

fn balanced(line: &str, tokens: Vec<Token>) -> Vec<Token> {
    let mut unmatched: Vec<(usize, u8)> = Vec::new();
    for style in STYLES {
        let bit = style.bit();
        let mut open: Option<usize> = None;
        for (i, token) in tokens.iter().enumerate() {
            let Token::Mark { mark, .. } = token else { continue };
            match *mark {
                Mark::Toggle(bits) if bits & bit != 0 => open = if open.is_some() { None } else { Some(i) },
                Mark::Open(bits) if bits & bit != 0 => match open {
                    Some(_) => unmatched.push((i, bit)),
                    None => open = Some(i),
                },
                Mark::Close(bits) if bits & bit != 0 => match open.take() {
                    Some(_) => {}
                    None => unmatched.push((i, bit)),
                },
                _ => {}
            }
        }
        if let Some(i) = open {
            unmatched.push((i, bit));
        }
    }
    let mut out = Vec::with_capacity(tokens.len());
    for (i, token) in tokens.into_iter().enumerate() {
        let dropped: u8 = unmatched.iter().filter(|(at, _)| *at == i).map(|(_, bit)| bit).sum();
        match token {
            Token::Mark { mark, source } if dropped != 0 => {
                let kept = match mark {
                    Mark::Toggle(bits) => bits & !dropped,
                    Mark::Open(bits) | Mark::Close(bits) => bits & !dropped,
                };
                let literal = match mark {
                    Mark::Toggle(_) if kept != 0 => source.start..source.start + star_width(dropped),
                    _ => source.clone(),
                };
                if !literal.is_empty() && literal.end <= line.len() {
                    out.push(Token::Unit { source: literal.clone() });
                }
                if kept != 0 {
                    let mark = match mark {
                        Mark::Toggle(_) => Mark::Toggle(kept),
                        Mark::Open(_) => Mark::Open(kept),
                        Mark::Close(_) => Mark::Close(kept),
                    };
                    out.push(Token::Mark { mark, source: literal.end..source.end });
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn star_width(bits: u8) -> usize {
    [Style::Bold, Style::Italic]
        .iter()
        .filter(|style| bits & style.bit() != 0)
        .map(|style| style.markers().0.len())
        .sum()
}

fn styled_units(tokens: &[Token]) -> Vec<Unit> {
    let mut styles = 0u8;
    let mut units = Vec::new();
    for token in tokens {
        match token {
            Token::Mark { mark: Mark::Toggle(bits), .. } => styles ^= bits,
            Token::Mark { mark: Mark::Open(bits), .. } => styles |= bits,
            Token::Mark { mark: Mark::Close(bits), .. } => styles &= !bits,
            Token::Unit { source } => units.push(Unit { source: source.clone(), styles }),
        }
    }
    units
}

fn settle_whitespace(line: &str, units: &mut [Unit]) {
    let blank = |unit: &Unit| line[unit.source.clone()].chars().all(char::is_whitespace);
    let mut i = 0;
    while i < units.len() {
        if !blank(&units[i]) {
            i += 1;
            continue;
        }
        let run_end = (i..units.len()).find(|&k| !blank(&units[k])).unwrap_or(units.len());
        let left = i.checked_sub(1).map_or(0, |k| units[k].styles);
        let right = units.get(run_end).map_or(0, |unit| unit.styles);
        for unit in &mut units[i..run_end] {
            unit.styles = left & right;
        }
        i = run_end;
    }
}

fn write_units(line: &str, units: &[Unit], selected: Range<usize>) -> (String, Range<usize>) {
    let mut out = String::new();
    let mut open: Vec<Style> = Vec::new();
    let mut cleared = 0..0;
    for (i, unit) in units.iter().enumerate() {
        let wanted: Vec<Style> = STYLES.iter().copied().filter(|style| unit.styles & style.bit() != 0).collect();
        if let Some(stale) = open.iter().position(|style| !wanted.contains(style)) {
            for style in open.drain(stale..).rev().collect::<Vec<_>>() {
                out.push_str(style.markers().1);
            }
        }
        for style in wanted {
            if !open.contains(&style) {
                out.push_str(style.markers().0);
                open.push(style);
            }
        }
        if i == selected.start {
            cleared.start = out.len();
        }
        out.push_str(&line[unit.source.clone()]);
        if i + 1 == selected.end {
            cleared.end = out.len();
        }
    }
    for style in open.into_iter().rev() {
        out.push_str(style.markers().1);
    }
    (out, cleared)
}

#[cfg(test)]
mod clearing {
    use super::*;

    const OPEN: char = '⟦';
    const CLOSE: char = '⟧';

    fn cleared(marked: &str) -> String {
        let start = marked.find(OPEN).expect("the selection opens with ⟦");
        let end = marked.find(CLOSE).expect("the selection closes with ⟧") - OPEN.len_utf8();
        let text = marked.replacen(OPEN, "", 1).replacen(CLOSE, "", 1);
        let edit = clear_styles(&text, start..end);
        let mut out = text.clone();
        out.replace_range(edit.replaced.clone(), &edit.replacement);
        format!("{}{OPEN}{}{CLOSE}{}", &out[..edit.selected.start], &out[edit.selected.clone()], &out[edit.selected.end..])
    }

    fn is(got: String, wanted: &str, what: &str) -> Result<(), String> {
        match got == wanted {
            true => Ok(()),
            false => Err(format!("{what}: got {got:?}, wanted {wanted:?}")),
        }
    }

    #[test]
    fn a_selection_inside_bold_leaves_the_bold_either_side() {
        is(cleared("**bold ⟦and⟧ more**"), "**bold** ⟦and⟧ **more**", "the middle word of a bold phrase")
            .expect("the selected word loses bold and the words beside it keep it, closed at the word and not the space");
        is(cleared("⟦bold and more⟧"), "⟦bold and more⟧", "the same words with no style")
            .expect("text with no markers comes back byte for byte");
    }

    #[test]
    fn nested_and_overlapping_styles_all_come_off() {
        is(cleared("⟦**bold *both***⟧"), "⟦bold both⟧", "bold with italic nested at its end")
            .expect("every marker inside the selection goes");
        is(cleared("⟦***x** y*⟧ z"), "⟦x y⟧ z", "bold italic, then italic alone")
            .expect("a triple star that opens two styles is taken apart as two");
        is(cleared("⟦<u>~~x~~</u>⟧"), "⟦x⟧", "strike inside underline")
            .expect("underline and strike are styles too");
        is(cleared("*a ⟦**b**⟧ c*"), "*a* ⟦b⟧ *c*", "bold inside italic, with only the bold word selected")
            .expect("the italic around the selection is closed before it and opened again after");
    }

    #[test]
    fn code_links_and_loose_stars_are_text_not_style() {
        is(cleared("⟦2 * 3 = `**x**`⟧"), "⟦2 * 3 = `**x**`⟧", "arithmetic and a code span holding stars")
            .expect("a star between spaces is a times sign, and a code span is never restyled");
        is(cleared("⟦**unclosed and [a](b*c)⟧"), "⟦**unclosed and [a](b*c)⟧", "an opener with no closer, and a link")
            .expect("a marker with no partner is literal text, and a link is left whole");
    }

    #[test]
    fn a_selection_over_lines_clears_each_line() {
        is(cleared("**a ⟦b**\n*c⟧ d*"), "**a** ⟦b\nc⟧ *d*", "a selection from inside bold on one line to inside italic on the next")
            .expect("each line keeps its styles outside the selection");
    }
}
