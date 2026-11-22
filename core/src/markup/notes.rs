use std::collections::HashMap;
use std::ops::Range;

use super::inline::{inline_spans, Inline};
use super::{Doc, Mark};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoteKind {
    Source,
    Note,
    Term,
}

pub type Segment = (usize, Range<usize>);

struct Definition {
    kind: NoteKind,
    words: String,
    lines: Range<usize>,
    paragraphs: Vec<Vec<Segment>>,
}

struct InlineNote {
    line: usize,
    body: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cited {
    Defined(usize),
    Inline(usize),
}

pub struct Notes {
    definitions: Vec<Definition>,
    by_label: HashMap<String, usize>,
    inline: Vec<InlineNote>,
    inline_at: HashMap<(usize, usize), usize>,
    pub order: Vec<Cited>,
    markers: HashMap<Cited, String>,
    ranked: Vec<Cited>,
    entry_of: HashMap<Cited, usize>,
}

pub struct Cite {
    pub kind: NoteKind,
    pub marker: String,
    pub paragraphs: Vec<Vec<Segment>>,
    pub line: usize,
}

fn kind_of(label: &str) -> (NoteKind, String) {
    if let Some(words) = label.strip_prefix('*') {
        return (NoteKind::Term, words.trim().to_string());
    }
    if label.starts_with('#') {
        return (NoteKind::Note, String::new());
    }
    (NoteKind::Source, String::new())
}

fn definition_label(line: &str) -> Option<(&str, usize)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let rest = line[indent..].strip_prefix("[^")?;
    let close = rest.find("]:")?;
    let label = &rest[..close];
    (!label.is_empty() && !label.contains(']')).then_some((label, indent + 2 + close + 2))
}

fn indent_cols(line: &str) -> usize {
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

fn starts_block(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("[^") && definition_label(line).is_some()
        || t.starts_with('#')
        || t.starts_with('>')
        || t.starts_with('|')
        || t.starts_with("```")
        || t.starts_with("~~~")
        || t.starts_with("!>")
        || t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("+ ")
        || t.starts_with("---")
}

fn trimmed_range(line: &str, from: usize) -> Range<usize> {
    let body = &line[from..];
    let start = from + (body.len() - body.trim_start().len());
    let end = from + body.trim_end().len();
    start..end.max(start)
}

fn read_definitions(doc: &Doc) -> Vec<(String, Definition)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < doc.lines.len() {
        let Some((label, body_at)) = doc.prose[i].then(|| definition_label(doc.lines[i])).flatten() else {
            i += 1;
            continue;
        };
        let (kind, words) = kind_of(label);
        let mut paragraphs = vec![vec![(i, trimmed_range(doc.lines[i], body_at))]];
        let mut last = i;
        let mut j = i + 1;
        while j < doc.lines.len() && doc.prose[j] {
            let line = doc.lines[j];
            if line.trim().is_empty() {
                let next = (j + 1..doc.lines.len()).find(|&k| !doc.lines[k].trim().is_empty());
                match next {
                    Some(k) if doc.prose[k] && indent_cols(doc.lines[k]) >= 4 => {
                        paragraphs.push(vec![(k, trimmed_range(doc.lines[k], 0))]);
                        last = k;
                        j = k + 1;
                        continue;
                    }
                    _ => break,
                }
            }
            let continues = indent_cols(line) >= 4 || !starts_block(line);
            if !continues {
                break;
            }
            paragraphs.last_mut().expect("a definition opens with its first paragraph").push((j, trimmed_range(line, 0)));
            last = j;
            j += 1;
        }
        out.push((label.to_string(), Definition { kind, words, lines: i..last + 1, paragraphs }));
        i = last + 1;
    }
    out
}

fn note_spans(text: &str, base: usize) -> Vec<Range<usize>> {
    inline_spans(text, base)
        .into_iter()
        .filter(|(_, kind)| *kind == Inline::Note)
        .map(|(range, _)| range)
        .collect()
}

pub fn letter(n: usize) -> String {
    let mut n = n;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(b'a' + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8(out).expect("letters are ascii")
}

impl Notes {
    pub fn read(doc: &Doc) -> Notes {
        let mut notes = Notes {
            definitions: Vec::new(),
            by_label: HashMap::new(),
            inline: Vec::new(),
            inline_at: HashMap::new(),
            order: Vec::new(),
            markers: HashMap::new(),
            ranked: Vec::new(),
            entry_of: HashMap::new(),
        };
        for (label, def) in read_definitions(doc) {
            if notes.by_label.contains_key(&label) {
                continue;
            }
            notes.by_label.insert(label, notes.definitions.len());
            notes.definitions.push(def);
        }
        for (line_i, line) in doc.lines.iter().enumerate() {
            if !doc.prose[line_i] {
                continue;
            }
            for span in note_spans(line, 0) {
                if let Some(cited) = notes.cited_at(doc, line_i, span) {
                    notes.cite(cited);
                }
            }
        }
        let mut walked = 0;
        while walked < notes.inline.len() {
            let (line, body) = (notes.inline[walked].line, notes.inline[walked].body.clone());
            for span in note_spans(&doc.lines[line][body.clone()], body.start) {
                if let Some(cited) = notes.lookup(doc, line, span) {
                    notes.cite(cited);
                }
            }
            walked += 1;
        }
        notes.number();
        notes
    }

    fn cited_at(&mut self, doc: &Doc, line: usize, span: Range<usize>) -> Option<Cited> {
        let text = &doc.lines[line][span.clone()];
        match text.starts_with("[*") {
            true => Some(Cited::Inline(self.create_inline(doc, line, span))),
            false => self.lookup(doc, line, span),
        }
    }

    fn create_inline(&mut self, doc: &Doc, line: usize, span: Range<usize>) -> usize {
        let body = trimmed_range(&doc.lines[line][..span.end - 1], span.start + 2);
        for inner in note_spans(&doc.lines[line][body.clone()], body.start) {
            if doc.lines[line][inner.clone()].starts_with("[*") {
                self.create_inline(doc, line, inner);
            }
        }
        let id = self.inline.len();
        self.inline.push(InlineNote { line, body });
        self.inline_at.insert((line, span.start), id);
        id
    }

    fn lookup(&self, doc: &Doc, line: usize, span: Range<usize>) -> Option<Cited> {
        let text = &doc.lines[line][span.clone()];
        match text.strip_prefix("[^") {
            Some(label) => self.by_label.get(&label[..label.len() - 1]).map(|&i| Cited::Defined(i)),
            None => self.inline_at.get(&(line, span.start)).map(|&i| Cited::Inline(i)),
        }
    }

    fn cite(&mut self, cited: Cited) {
        if !self.order.contains(&cited) {
            self.order.push(cited);
        }
    }

    pub fn kind(&self, cited: Cited) -> NoteKind {
        match cited {
            Cited::Defined(i) => self.definitions[i].kind,
            Cited::Inline(_) => NoteKind::Note,
        }
    }

    fn number(&mut self) {
        let (mut sources, mut lettered) = (0, 0);
        for &cited in &self.order {
            let marker = match (self.kind(cited), cited) {
                (NoteKind::Source, _) => {
                    sources += 1;
                    format!("[{sources}]")
                }
                (NoteKind::Note, _) => {
                    lettered += 1;
                    format!("[{}]", letter(lettered))
                }
                (NoteKind::Term, Cited::Defined(i)) => self.definitions[i].words.clone(),
                (NoteKind::Term, Cited::Inline(_)) => unreachable!("an inline note is never a term"),
            };
            self.markers.insert(cited, marker);
        }
        let rank = |kind: NoteKind| match kind {
            NoteKind::Note => 0,
            NoteKind::Term => 1,
            NoteKind::Source => 2,
        };
        let mut ranked = self.order.clone();
        ranked.sort_by_key(|&cited| rank(self.kind(cited)));
        self.entry_of = ranked.iter().enumerate().map(|(entry, &cited)| (cited, entry)).collect();
        self.ranked = ranked;
    }

    pub fn defined_lines(&self) -> impl Iterator<Item = usize> + '_ {
        self.definitions.iter().flat_map(|d| d.lines.clone())
    }

    pub fn last_defined_line(&self) -> Option<usize> {
        self.definitions.iter().map(|d| d.lines.end - 1).max()
    }

    pub fn marks_in(&self, doc: &Doc, line: usize, text: &str, base: usize) -> Vec<Mark> {
        note_spans(text, base)
            .into_iter()
            .filter_map(|span| {
                let cited = self.lookup(doc, line, span.clone())?;
                let text = self.markers.get(&cited)?.clone();
                Some(Mark::Replace { range: span, text, kind: self.kind(cited), entry: self.entry_of[&cited] })
            })
            .collect()
    }

    pub fn cites(&self) -> Vec<Cite> {
        self.ranked
            .iter()
            .map(|&cited| {
                let (paragraphs, line) = match cited {
                    Cited::Defined(i) => (self.definitions[i].paragraphs.clone(), self.definitions[i].lines.start),
                    Cited::Inline(i) => {
                        let note = &self.inline[i];
                        (vec![vec![(note.line, note.body.clone())]], note.line)
                    }
                };
                Cite { kind: self.kind(cited), marker: self.markers[&cited].clone(), paragraphs, line }
            })
            .collect()
    }
}
