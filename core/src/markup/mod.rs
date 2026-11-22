pub mod css;
pub mod image;
pub mod inline;
pub mod notes;
pub mod style;
pub mod table;

use std::collections::HashMap;
use std::ops::Range;

pub use css::{Ink, Look, Rgba};
pub use notes::NoteKind;

use crate::doc::{classify_document, LineKind};
use inline::{inline_spans, Inline};
use notes::Notes;
use style::{block_tag, CellSite, Styles, TableArm};

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Hide(Range<usize>),
    Replace { range: Range<usize>, text: String, kind: NoteKind, entry: usize },
    Paint { range: Range<usize>, look: Look },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineMarkup {
    pub collapse: bool,
    pub marks: Vec<Mark>,
    pub band: Option<Band>,
    pub lead: Option<Range<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band {
    pub group: u8,
    pub child: Option<u8>,
    pub top: bool,
    pub bottom: bool,
    pub opens_child: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Text,
    Code,
    Link,
    Note(NoteKind, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub text: String,
    pub look: Look,
    pub role: Role,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub look: Look,
    pub pieces: Vec<Piece>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NoteEntry {
    pub kind: NoteKind,
    pub marker: String,
    pub paragraphs: Vec<Vec<Piece>>,
    pub line: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Markup {
    pub lines: Vec<LineMarkup>,
    pub tables: HashMap<usize, Vec<Vec<Cell>>>,
    pub notes: Vec<NoteEntry>,
    pub notes_after: Option<usize>,
}

pub struct Doc<'a> {
    pub lines: Vec<&'a str>,
    pub prose: Vec<bool>,
}

fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

pub fn style_blocks(lines: &[&str]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut i = 0;
    while i < lines.len() {
        if is_fence(lines[i]) {
            in_fence = !in_fence;
        }
        let opens = !in_fence
            && lines[i].trim_start().strip_prefix("\\style").is_some_and(|rest| rest.trim_start().starts_with('{'));
        if !opens {
            i += 1;
            continue;
        }
        match (i..lines.len()).find(|&j| lines[j].trim_end().ends_with("}\\")) {
            Some(close) => {
                out.push(i..close + 1);
                i = close + 1;
            }
            None => i += 1,
        }
    }
    out
}

fn style_body(lines: &[&str], block: Range<usize>) -> String {
    let joined = lines[block].join("\n");
    let open = joined.find('{').map(|o| o + 1).unwrap_or(0);
    let close = joined.rfind("}\\").unwrap_or(joined.len()).max(open);
    joined[open..close].to_string()
}

fn list_marker_len(line: &str) -> Option<usize> {
    let t = line.trim_start();
    let lead = line.len() - t.len();
    let bytes = t.as_bytes();
    if matches!(bytes.first(), Some(b'-' | b'*' | b'+')) && matches!(bytes.get(1), Some(b' ' | b'\t')) {
        return Some(lead + 2);
    }
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    let ordered = (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && matches!(bytes.get(digits + 1), Some(b' ' | b'\t'));
    ordered.then_some(lead + digits + 2)
}

fn indent_of(line: &str) -> usize {
    let mut cols = 0;
    for b in line.bytes() {
        match b {
            b' ' => cols += 1,
            b'\t' => cols += 4 - cols % 4,
            _ => break,
        }
    }
    cols
}

struct Builder<'a> {
    doc: Doc<'a>,
    styles: Styles,
    notes: Notes,
    out: Vec<LineMarkup>,
    tables: HashMap<usize, Vec<Vec<Cell>>>,
}

pub fn compute(text: &str) -> Markup {
    let lines: Vec<&str> = text.split('\n').collect();
    let kinds = classify_document(text);
    let blocks = style_blocks(&lines);
    let mut prose = Vec::with_capacity(lines.len());
    let (mut in_fence, mut in_math) = (false, false);
    for (i, line) in lines.iter().enumerate() {
        let fence = !in_math && is_fence(line);
        let math = !in_fence && line.trim() == "$$";
        let markdown = kinds.get(i).is_none_or(|k| k.kind == LineKind::Markdown);
        prose.push(markdown && !in_fence && !in_math && !fence && !math);
        in_fence ^= fence;
        in_math ^= math;
    }
    let mut styles = Styles::default();
    let mut out = vec![LineMarkup::default(); lines.len()];
    for block in &blocks {
        styles.read(&style_body(&lines, block.clone()));
        for i in block.clone() {
            prose[i] = false;
            out[i].collapse = true;
        }
    }
    let doc = Doc { lines, prose };
    let notes = Notes::read(&doc);
    let mut b = Builder { doc, styles, notes, out, tables: HashMap::new() };
    b.lay_out();
    let entries = b.entries();
    let notes_after = match entries.is_empty() {
        true => None,
        false => Some(b.notes.last_defined_line().unwrap_or(b.doc.lines.len().saturating_sub(1))),
    };
    Markup { lines: b.out, tables: b.tables, notes: entries, notes_after }
}

impl Builder<'_> {
    fn line_marks(&self, line: usize, range: Range<usize>) -> Vec<Mark> {
        let text = &self.doc.lines[line][range.clone()];
        let mut marks = self.notes.marks_in(&self.doc, line, text, range.start);
        marks.extend(self.styles.inline_marks(self.doc.lines[line], range));
        marks
    }

    fn lay_out(&mut self) {
        for line in self.notes.defined_lines().collect::<Vec<_>>() {
            self.out[line].collapse = true;
        }
        let mut bound: Option<Vec<TableArm>> = None;
        let mut pending: Option<Look> = None;
        let mut i = 0;
        while i < self.doc.lines.len() {
            if !self.doc.prose[i] || self.out[i].collapse {
                i += 1;
                continue;
            }
            let line = self.doc.lines[i];
            if let Some(names) = block_tag(line) {
                if let Some(arms) = self.styles.binding(&names) {
                    bound = Some(arms.to_vec());
                    self.out[i].collapse = true;
                    i += 1;
                    continue;
                }
                if self.styles.all_styles(&names) {
                    pending = self.styles.look(&names);
                    self.out[i].collapse = true;
                    i += 1;
                    continue;
                }
            }
            if table::is_table_start(&self.doc.lines, i) {
                let end = table::table_end(&self.doc.lines, i);
                let cells = self.table(i..end, bound.take().as_deref().unwrap_or_default(), pending.take());
                self.tables.insert(i, cells);
                i = end;
                continue;
            }
            if line.trim().is_empty() {
                i += 1;
                continue;
            }
            bound = None;
            let block_look = pending.take();
            if image::is_image_line(line) {
                self.out[i].collapse = true;
                i += 1;
                continue;
            }
            if let Some(look) = block_look {
                self.paint_block(i, look);
            }
            self.keypoint(i);
            let marks = self.line_marks(i, 0..line.len());
            self.out[i].marks.extend(marks);
            i += 1;
        }
        self.list_groups();
    }

    fn block_end(&self, start: usize) -> usize {
        let listed = list_marker_len(self.doc.lines[start]).is_some();
        let mut end = start;
        while end < self.doc.lines.len() && self.doc.prose[end] {
            if self.doc.lines[end].trim().is_empty() {
                let next = (end + 1..self.doc.lines.len()).find(|&k| !self.doc.lines[k].trim().is_empty());
                let continues = next.is_some_and(|k| {
                    listed && (list_marker_len(self.doc.lines[k]).is_some() || indent_of(self.doc.lines[k]) >= 2)
                });
                if !continues {
                    break;
                }
            }
            end += 1;
        }
        end
    }

    fn paint_block(&mut self, start: usize, look: Look) {
        for i in start..self.block_end(start) {
            let line = self.doc.lines[i];
            let lead = line.len() - line.trim_start().len();
            if lead < line.trim_end().len() {
                self.out[i].marks.insert(0, Mark::Paint { range: lead..line.trim_end().len(), look });
            }
        }
    }

    fn keypoint(&mut self, i: usize) {
        let line = self.doc.lines[i];
        let lead = line.len() - line.trim_start().len();
        let Some(rest) = line[lead..].strip_prefix("!>") else { return };
        let text_at = lead + 2 + (rest.len() - rest.trim_start().len());
        self.out[i].marks.push(Mark::Hide(lead..text_at));
        let look = Look { bold: Some(true), underline: Some(true), ..Look::default() };
        if text_at < line.len() {
            self.out[i].marks.insert(0, Mark::Paint { range: text_at..line.len(), look });
        }
    }

    fn list_groups(&mut self) {
        let lines = &self.doc.lines;
        let mut group = 0u8;
        let mut i = 0;
        while i < lines.len() {
            let Some(marker) = self.doc.prose[i].then(|| list_marker_len(lines[i])).flatten() else {
                i += 1;
                continue;
            };
            let base = indent_of(lines[i]);
            let run_end = self.block_end(i);
            let mut items: Vec<usize> = (i..run_end).filter(|&k| list_marker_len(lines[k]).is_some()).collect();
            items.retain(|&k| !self.out[k].collapse);
            let tops: Vec<usize> = items.iter().copied().filter(|&k| indent_of(lines[k]) <= base + 1).collect();
            for (n, &top) in tops.iter().enumerate() {
                let until = tops.get(n + 1).copied().unwrap_or(run_end);
                let below: Vec<usize> = items.iter().copied().filter(|&k| k > top && k < until).collect();
                let Some(child_indent) = below.iter().map(|&k| indent_of(lines[k])).min() else { continue };
                let label_at = if top == i { marker } else { list_marker_len(lines[top]).expect("a top item is a list item") };
                let label = Look { bold: Some(true), color: Some(Ink::Slot(group)), ..Look::default() };
                self.out[top].marks.insert(0, Mark::Paint { range: label_at..lines[top].trim_end().len(), look: label });
                let children: Vec<usize> = below.iter().copied().filter(|&k| indent_of(lines[k]) == child_indent).collect();
                let end = (top..until).rev().find(|&k| !lines[k].trim().is_empty()).map_or(top + 1, |k| k + 1);
                for (line, out) in self.out.iter_mut().enumerate().take(end).skip(top) {
                    let child = children.iter().rposition(|&c| c <= line).map(|slot| slot as u8);
                    let opens_child = children.contains(&line);
                    out.band = Some(Band { group, child, top: line == top, bottom: line + 1 == end, opens_child });
                }
                group = group.wrapping_add(1);
                for (slot, &child) in children.iter().enumerate() {
                    let at = list_marker_len(lines[child]).expect("a child is a list item");
                    let Some(colon) = lines[child][at..].find(':') else { continue };
                    if lines[child][at..at + colon].chars().count() > 40 {
                        continue;
                    }
                    let rest = &lines[child][at + colon + 1..];
                    let text_at = at + colon + 1 + (rest.len() - rest.trim_start().len());
                    let lead = Look { bold: Some(true), color: Some(Ink::Slot(slot as u8)), ..Look::default() };
                    self.out[child].marks.insert(0, Mark::Paint { range: at..at + colon, look: lead });
                    self.out[child].marks.push(Mark::Hide(at + colon..text_at));
                    self.out[child].lead = Some(at..at + colon);
                }
            }
            i = run_end.max(i + 1);
        }
    }

    fn table(&self, rows: Range<usize>, bound: &[TableArm], base: Option<Look>) -> Vec<Vec<Cell>> {
        let lines = &self.doc.lines;
        let delimiter = rows.start + 1;
        let row_lines: Vec<usize> = rows.filter(|&r| r != delimiter).collect();
        let header = row_lines[0];
        let mut col_of: HashMap<String, usize> = HashMap::new();
        for (c, range) in table::cell_ranges(lines[header]).into_iter().enumerate() {
            col_of.entry(self.styles.plain(lines[header], range).to_lowercase()).or_insert(c + 1);
        }
        row_lines
            .iter()
            .enumerate()
            .map(|(row, &line)| {
                let ranges = table::cell_ranges(lines[line]);
                let first = ranges.first().map(|r| self.styles.plain(lines[line], r.clone())).unwrap_or_default();
                ranges
                    .into_iter()
                    .enumerate()
                    .map(|(c, range)| {
                        let site = CellSite { row, col: c + 1, first: first.clone(), col_of: &col_of };
                        self.cell(line, range, &site, bound, base)
                    })
                    .collect()
            })
            .collect()
    }

    fn cell(&self, line: usize, range: Range<usize>, site: &CellSite<'_>, bound: &[TableArm], base: Option<Look>) -> Cell {
        let text = self.doc.lines[line];
        let (names, mut marks) = match self.styles.cell_marks(text, range.clone()) {
            Some(tagged) => tagged,
            None => {
                let (names, kept) = self.styles.cell_look(site, text, range.clone(), bound);
                let mut hides = Vec::new();
                if kept.start > range.start {
                    hides.push(Mark::Hide(range.start..kept.start));
                }
                if kept.end < range.end {
                    hides.push(Mark::Hide(kept.end..range.end));
                }
                (names, hides)
            }
        };
        marks.extend(self.notes.marks_in(&self.doc, line, &text[range.clone()], range.start));
        let own = self.styles.look(&names).unwrap_or_default();
        let look = base.unwrap_or_default().over(own);
        Cell { look, pieces: project(text, range, &marks) }
    }

    fn entries(&self) -> Vec<NoteEntry> {
        let entries: Vec<NoteEntry> = self
            .notes
            .cites()
            .into_iter()
            .map(|cite| {
                let paragraphs = cite
                    .paragraphs
                    .iter()
                    .map(|segments| {
                        let mut pieces = Vec::new();
                        for (n, (line, range)) in segments.iter().enumerate() {
                            if n > 0 {
                                pieces.push(Piece { text: " ".to_string(), look: Look::default(), role: Role::Text });
                            }
                            let marks = self.line_marks(*line, range.clone());
                            pieces.extend(project(self.doc.lines[*line], range.clone(), &marks));
                        }
                        pieces
                    })
                    .collect();
                NoteEntry { kind: cite.kind, marker: cite.marker, paragraphs, line: cite.line }
            })
            .collect();
        entries
    }
}

pub fn project(text: &str, range: Range<usize>, marks: &[Mark]) -> Vec<Piece> {
    let md = inline_spans(&text[range.clone()], range.start);
    let mut cuts = vec![range.start, range.end];
    let clip = |r: &Range<usize>| r.start.max(range.start)..r.end.min(range.end);
    for mark in marks {
        let r = match mark {
            Mark::Hide(r) | Mark::Replace { range: r, .. } | Mark::Paint { range: r, .. } => clip(r),
        };
        cuts.extend([r.start, r.end]);
    }
    for (r, _) in &md {
        cuts.extend([r.start, r.end]);
    }
    cuts.retain(|&c| c >= range.start && c <= range.end);
    cuts.sort_unstable();
    cuts.dedup();

    let covers = |r: &Range<usize>, a: usize, b: usize| r.start <= a && b <= r.end;
    let replaced_note = |a: usize, b: usize| {
        marks.iter().any(|m| matches!(m, Mark::Replace { range: r, .. } if covers(r, a, b)))
    };
    let mut pieces: Vec<Piece> = Vec::new();
    let push = |piece: Piece, pieces: &mut Vec<Piece>| match pieces.last_mut() {
        Some(last) if last.look == piece.look && last.role == piece.role && !matches!(piece.role, Role::Note(..)) => {
            last.text.push_str(&piece.text)
        }
        _ => pieces.push(piece),
    };
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        for mark in marks {
            if let Mark::Replace { range: r, text, kind, entry } = mark && r.start == a {
                push(Piece { text: text.clone(), look: Look::default(), role: Role::Note(*kind, *entry) }, &mut pieces);
            }
        }
        let hidden = replaced_note(a, b)
            || marks.iter().any(|m| matches!(m, Mark::Hide(r) if covers(r, a, b)))
            || md.iter().any(|(r, kind)| matches!(kind, Inline::Marker | Inline::LinkUrl) && covers(r, a, b));
        if hidden || a == b {
            continue;
        }
        let mut look = Look::default();
        let mut role = Role::Text;
        for (r, kind) in &md {
            if !covers(r, a, b) {
                continue;
            }
            match kind {
                Inline::Bold => look.bold = Some(true),
                Inline::Italic => look.italic = Some(true),
                Inline::BoldItalic => {
                    look.bold = Some(true);
                    look.italic = Some(true);
                }
                Inline::Code => role = Role::Code,
                Inline::LinkText => role = Role::Link,
                Inline::Marker | Inline::LinkUrl | Inline::Note => {}
            }
        }
        for mark in marks {
            if let Mark::Paint { range: r, look: paint } = mark && covers(r, a, b) {
                look = look.over(*paint);
            }
        }
        push(Piece { text: text[a..b].to_string(), look, role }, &mut pieces);
    }
    pieces
}

#[cfg(test)]
mod tests;
