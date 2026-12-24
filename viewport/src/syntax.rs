use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use iced_wgpu::core::text::highlighter;
use iced_wgpu::core::{Color, Font};
use iced_wgpu::core::font::{Weight, Style as FontStyle};
use acord_core::highlight::{self, HighlightSpan};
use acord_core::doc::{classify_document, LineKind};
use acord_core::markup::inline::{inline_spans, Inline};
use acord_core::markup::style;
use crate::editor::{RESULT_PREFIX, ERROR_PREFIX};
use crate::fonts::{CODE_FONT, HEADING_FONT, TEXT_FONT};
use crate::palette;

pub const EVAL_RESULT_KIND: u8 = 24;
pub const EVAL_ERROR_KIND: u8 = 25;

// cordial token IDs, starting at 50 above the markdown range.
const COR_EVAL_SIGIL: u8 = 50;
const COR_EVAL_TABLE_SUFFIX: u8 = 68;
const COR_EVAL_TREE_SUFFIX: u8 = 69;
const COR_AT_SIGIL: u8 = 51;
const COR_COLON_COLON: u8 = 52;
const COR_REF_COLON: u8 = 53;
const COR_TABLE_NAME: u8 = 54;
const COR_BLOCK_NAME: u8 = 55;
const COR_CELL_ADDR: u8 = 56;
const COR_KEYWORD: u8 = 57;
const COR_BUILTIN_FN: u8 = 58;
const COR_NUMBER: u8 = 59;
const COR_STRING: u8 = 60;
const COR_COMMENT: u8 = 61;
const COR_OPERATOR: u8 = 62;
const COR_BRACKET: u8 = 63;
const COR_TYPE_ANN: u8 = 64;
const COR_DEFINITION: u8 = 65;
const COR_TYPE_NAME: u8 = 66;

// per-identifier rainbow: 8 palette slots, hop-of-3 stride to separate adjacent names.
const USER_IDENT_BASE: u8 = 70;
pub const USER_IDENT_PALETTE_SIZE: u8 = 8;
pub const USER_IDENT_HOP: u32 = 3;
const USER_CONST_OFFSET: u8 = USER_IDENT_PALETTE_SIZE;
const USER_IDENT_KINDS: std::ops::Range<u8> = USER_IDENT_BASE..USER_IDENT_BASE + 2 * USER_IDENT_PALETTE_SIZE;

fn is_user_const(kind: u8) -> bool {
    USER_IDENT_KINDS.contains(&kind) && kind - USER_IDENT_BASE >= USER_CONST_OFFSET
}

/// maps an index into the 8-slot rainbow palette via hop-of-3 stride.
pub fn rainbow_color(idx: u32) -> Color {
    let slot = ((idx * USER_IDENT_HOP) % USER_IDENT_PALETTE_SIZE as u32) as u8;
    highlight_color(USER_IDENT_BASE + slot)
}

pub fn ident_color(slot: u8) -> Color {
    highlight_color(USER_IDENT_BASE + slot)
}

const MD_HEADING_MARKER: u8 = 26;
const MD_H1: u8 = 27;
const MD_H2: u8 = 28;
const MD_H3: u8 = 29;
const MD_BOLD: u8 = 30;
const MD_ITALIC: u8 = 31;
const MD_INLINE_CODE: u8 = 32;
const MD_FORMAT_MARKER: u8 = 33;
const MD_LINK_TEXT: u8 = 34;
const MD_LINK_URL: u8 = 35;
const MD_BLOCKQUOTE_MARKER: u8 = 36;
const MD_BLOCKQUOTE: u8 = 37;
const MD_LIST_MARKER: u8 = 38;
const MD_FENCE_MARKER: u8 = 39;
const MD_CODE_BLOCK: u8 = 40;
const MD_HR: u8 = 41;
const MD_TASK_OPEN: u8 = 42;
const MD_TASK_DONE: u8 = 43;
const MD_BOLD_ITALIC: u8 = 44;
const MD_TASK_TEXT_DONE: u8 = 45;
const MD_NOTE: u8 = 46;
const MD_STYLE_TAG: u8 = 47;
const ACORD_WRITTEN: u8 = 48;

#[derive(Clone)]
pub struct SyntaxSettings {
    pub lang: String,
    pub source: String,
    pub written: Vec<usize>,
    /// doc-wide user-ident to rainbow-slot map, computed across all text blocks.
    pub user_idents: HashMap<String, u8>,
    /// optional extra keywords/builtins layered on top of Cordial.
    pub rules: SyntaxRules,
    pub highlights: Arc<BlockHighlights>,
}

impl PartialEq for SyntaxSettings {
    fn eq(&self, other: &Self) -> bool {
        self.lang == other.lang
            && self.source == other.source
            && self.written == other.written
            && self.user_idents == other.user_idents
            && self.rules == other.rules
            && Arc::ptr_eq(&self.highlights, &other.highlights)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockSection {
    pub start: usize,
    pub line: usize,
    pub detected: &'static str,
    pub shown: Option<&'static str>,
}

#[derive(Debug, Default)]
pub struct BlockHighlights {
    pub source: String,
    pub lang: String,
    pub pick_generation: u64,
    lines: Vec<Vec<(Range<usize>, SyntaxHighlight)>>,
    pub sections: Vec<BlockSection>,
    pub usage: Vec<(&'static str, usize)>,
}

impl BlockHighlights {
    pub fn none() -> Arc<BlockHighlights> {
        static NONE: LazyLock<Arc<BlockHighlights>> = LazyLock::new(Default::default);
        NONE.clone()
    }

    pub fn of(source: &str, lang: &str, pick_generation: u64, pick: &dyn Fn(usize) -> highlight::Choice) -> BlockHighlights {
        let starts = line_starts(source);
        let mut found = highlight::Highlighted::default();
        match lang.is_empty() {
            false => found = highlight::highlight(source, lang, pick),
            true => {
                for (body, fence_lang) in fenced_bodies(source, &starts) {
                    let inner = highlight::highlight(&source[body.clone()], fence_lang, &|start| pick(body.start + start));
                    found.spans.extend(inner.spans.into_iter().map(|s| HighlightSpan { start: body.start + s.start, end: body.start + s.end, kind: s.kind }));
                    found.sections.extend(inner.sections.into_iter().map(|s| highlight::Section { start: body.start + s.start, ..s }));
                    for (name, bytes) in inner.usage {
                        match found.usage.iter_mut().find(|(have, _)| *have == name) {
                            Some((_, total)) => *total += bytes,
                            None => found.usage.push((name, bytes)),
                        }
                    }
                }
            }
        }
        let line_of = |byte: usize| starts.partition_point(|&s| s <= byte) - 1;
        BlockHighlights {
            source: source.to_string(),
            lang: lang.to_string(),
            pick_generation,
            lines: by_line(source, &starts, &found.spans),
            sections: found
                .sections
                .into_iter()
                .map(|s| BlockSection { start: s.start, line: line_of(s.start), detected: s.detected, shown: s.shown })
                .collect(),
            usage: found.usage,
        }
    }

    fn line(&self, line: usize) -> &[(Range<usize>, SyntaxHighlight)] {
        self.lines.get(line).map(Vec::as_slice).unwrap_or_default()
    }
}

fn line_starts(source: &str) -> Vec<usize> {
    std::iter::once(0).chain(source.match_indices('\n').map(|(at, _)| at + 1)).collect()
}

fn by_line(source: &str, starts: &[usize], spans: &[HighlightSpan]) -> Vec<Vec<(Range<usize>, SyntaxHighlight)>> {
    let mut lines = vec![Vec::new(); starts.len()];
    for span in spans {
        let mut line = starts.partition_point(|&s| s <= span.start) - 1;
        while line < starts.len() && starts[line] < span.end {
            let line_end = starts.get(line + 1).map_or(source.len(), |&next| next - 1);
            let start = span.start.max(starts[line]);
            let end = span.end.min(line_end);
            if start < end {
                lines[line].push((start - starts[line]..end - starts[line], SyntaxHighlight::of(span.kind)));
            }
            line += 1;
        }
    }
    lines
}

fn fenced_bodies(source: &str, starts: &[usize]) -> Vec<(Range<usize>, &'static str)> {
    let decors = compute_line_decors(source);
    let lines: Vec<&str> = source.split('\n').collect();
    let is_fence = |i: usize| decors.get(i) == Some(&LineDecor::FenceMarker);
    let mut bodies = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !is_fence(i) {
            i += 1;
            continue;
        }
        let label = lines[i].trim_start().trim_start_matches('`').trim();
        let close = (i + 1..lines.len()).find(|&j| is_fence(j)).unwrap_or(lines.len());
        let body_start = starts.get(i + 1).copied().unwrap_or(source.len());
        let body_end = starts.get(close).map_or(source.len(), |&s| s - 1).max(body_start);
        if let Some(lang) = highlight::resolve(label)
            && body_end > body_start
        {
            bodies.push((body_start..body_end, lang));
        }
        i = close + 1;
    }
    bodies
}

/// extensible token table for languages built on top of Cordial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxRules {
    pub extra_keywords: std::collections::BTreeSet<String>,
    pub extra_builtins: std::collections::BTreeSet<String>,
    pub extra_types: std::collections::BTreeSet<String>,
    /// when true, the hardcoded Cordial keywords/builtins remain active.
    pub include_cordial: bool,
    /// routes every non-fenced line through the Cordial scanner, bypassing the line classifier.
    pub assume_cordial: bool,
}

impl SyntaxRules {
    /// fresh table with the Cordial defaults active.
    pub fn cordial() -> Self {
        Self {
            extra_keywords: Default::default(),
            extra_builtins: Default::default(),
            extra_types: Default::default(),
            include_cordial: true,
            assume_cordial: false,
        }
    }

    /// fresh table with no defaults at all.
    pub fn empty() -> Self {
        Self {
            extra_keywords: Default::default(),
            extra_builtins: Default::default(),
            extra_types: Default::default(),
            include_cordial: false,
            assume_cordial: false,
        }
    }

    /// builder for the assume_cordial flag.
    pub fn assume_cordial(mut self, on: bool) -> Self {
        self.assume_cordial = on;
        self
    }

    pub fn keyword(mut self, w: impl Into<String>) -> Self {
        self.extra_keywords.insert(w.into());
        self
    }

    pub fn builtin(mut self, w: impl Into<String>) -> Self {
        self.extra_builtins.insert(w.into());
        self
    }

    pub fn ty(mut self, w: impl Into<String>) -> Self {
        self.extra_types.insert(w.into());
        self
    }

    pub fn keywords<I, S>(mut self, items: I) -> Self
    where I: IntoIterator<Item = S>, S: Into<String>
    {
        self.extra_keywords.extend(items.into_iter().map(Into::into));
        self
    }

    pub fn builtins<I, S>(mut self, items: I) -> Self
    where I: IntoIterator<Item = S>, S: Into<String>
    {
        self.extra_builtins.extend(items.into_iter().map(Into::into));
        self
    }
}

impl Default for SyntaxRules {
    fn default() -> Self { Self::cordial() }
}

#[derive(Clone, Copy, Debug)]
pub struct SyntaxHighlight {
    pub kind: u8,
    pub in_code_block: bool,
}

impl SyntaxHighlight {
    pub fn of(kind: u8) -> SyntaxHighlight {
        SyntaxHighlight { kind, in_code_block: false }
    }

    pub fn font(&self, base: Font) -> Option<Font> {
        match self.in_code_block {
            true => Some(highlight_font(self.kind, CODE_FONT).unwrap_or(CODE_FONT)),
            false => highlight_font(self.kind, base),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineDecor {
    None,
    CodeBlock,
    Blockquote,
    HorizontalRule,
    FenceMarker,
}

pub struct SyntaxHighlighter {
    lang: String,
    line_kinds: Vec<LineKind>,
    inline_doc_lines: Vec<bool>,
    current_line: usize,
    line_decors: Vec<LineDecor>,
    user_idents: HashMap<String, u8>,
    highlights: Arc<BlockHighlights>,
    rules: SyntaxRules,
    written: Vec<usize>,
}

impl SyntaxHighlighter {
    fn rebuild(&mut self, source: &str) {
        let classified = classify_document(source);
        self.line_kinds = classified.into_iter().map(|cl| cl.kind).collect();

        let mut in_doc = false;
        self.inline_doc_lines = source
            .split('\n')
            .map(|line| {
                let starts = in_doc;
                if line.matches("\\\\\\").count() % 2 == 1 {
                    in_doc = !in_doc;
                }
                starts
            })
            .collect();

        self.line_decors = decors_of(source, &self.line_kinds);

        self.current_line = 0;
    }

    fn block_code(&self, ln: usize, line: &str) -> Vec<(Range<usize>, SyntaxHighlight)> {
        let code = |range: Range<usize>, kind: u8| (range, SyntaxHighlight { kind, in_code_block: true });
        let mut covered = Vec::new();
        let mut at = 0;
        for (range, highlight) in self.spans_on(ln, line) {
            if range.start > at {
                covered.push(code(at..range.start, MD_CODE_BLOCK));
            }
            at = at.max(range.end);
            covered.push(code(range, highlight.kind));
        }
        if at < line.len() {
            covered.push(code(at..line.len(), MD_CODE_BLOCK));
        }
        covered
    }

    fn spans_on(&self, ln: usize, line: &str) -> Vec<(Range<usize>, SyntaxHighlight)> {
        self.highlights
            .line(ln)
            .iter()
            .filter_map(|(range, highlight)| {
                let end = range.end.min(line.len());
                let whole_chars = line.is_char_boundary(range.start) && line.is_char_boundary(end);
                (range.start < end && whole_chars).then_some((range.start..end, *highlight))
            })
            .collect()
    }


    /// byte ranges of inline format markers on a non-fenced markdown line.
    pub fn line_marker_ranges(&self, line_idx: usize, line_text: &str) -> Vec<Range<usize>> {
        if line_idx >= self.line_kinds.len() {
            return Vec::new();
        }
        if self.line_kinds[line_idx] != LineKind::Markdown {
            return Vec::new();
        }
        if line_idx < self.line_decors.len() {
            match self.line_decors[line_idx] {
                LineDecor::CodeBlock
                | LineDecor::FenceMarker
                | LineDecor::HorizontalRule => return Vec::new(),
                _ => {}
            }
        }
        let t = line_text.trim();
        if t.len() >= 4 && t.starts_with("$$") && t.ends_with("$$") {
            let whole_line = 0..line_text.len();
            return Vec::from([whole_line]);
        }
        parse_inline(line_text, 0)
            .into_iter()
            .filter(|(_, h)| matches!(h.kind, MD_FORMAT_MARKER | MD_LINK_URL))
            .map(|(r, _)| r)
            .collect()
    }

    fn highlight_markdown(&self, line: &str) -> Vec<(Range<usize>, SyntaxHighlight)> {
        let trimmed = line.trim_start();
        let leading = line.len() - trimmed.len();

        if is_horizontal_rule(trimmed) {
            return vec![(0..line.len(), SyntaxHighlight::of(MD_HR))];
        }

        if let Some(level) = heading_level(trimmed) {
            let marker_end = leading + level + 1;
            let kind = match level {
                1 => MD_H1,
                2 => MD_H2,
                _ => MD_H3,
            };
            let mut spans = vec![
                (0..marker_end, SyntaxHighlight::of(MD_HEADING_MARKER)),
            ];
            if marker_end < line.len() {
                spans.push((marker_end..line.len(), SyntaxHighlight::of(kind)));
            }
            return spans;
        }

        if trimmed.starts_with("> ") || trimmed == ">" {
            let marker_end = leading + if trimmed.len() > 1 { 2 } else { 1 };
            let mut spans = vec![
                (0..marker_end, SyntaxHighlight::of(MD_BLOCKQUOTE_MARKER)),
            ];
            if marker_end < line.len() {
                let content = &line[marker_end..];
                let inner = parse_inline(content, marker_end);
                if inner.is_empty() {
                    spans.push((marker_end..line.len(), SyntaxHighlight::of(MD_BLOCKQUOTE)));
                } else {
                    spans.extend(inner);
                }
            }
            return spans;
        }

        if let Some(list_info) = list_marker_info(trimmed) {
            let (marker_len, marker_kind, done) = match list_info {
                ListKind::TaskOpen(n) => (n, MD_TASK_OPEN, false),
                ListKind::TaskDone(n) => (n, MD_TASK_DONE, true),
                ListKind::Plain(n) => (n, MD_LIST_MARKER, false),
            };
            let marker_end = leading + marker_len;
            let mut spans = vec![
                (0..marker_end, SyntaxHighlight::of(marker_kind)),
            ];
            if marker_end < line.len() {
                if done {
                    spans.push((marker_end..line.len(), SyntaxHighlight::of(MD_TASK_TEXT_DONE)));
                    return spans;
                }
                let content = &line[marker_end..];
                let inner = parse_inline(content, marker_end);
                if inner.is_empty() {
                    return spans;
                }
                spans.extend(inner);
            }
            return spans;
        }

        parse_inline(line, 0)
    }
}

/// assigns each introduced identifier (let, fn, for, params) a rainbow slot at doc scope.
pub fn scan_user_idents_in(source: &str) -> HashMap<String, u8> {
    let mut map: HashMap<String, u8> = HashMap::new();
    let mut next_slot: u32 = 0;

    for line in source.split('\n') {
        let trimmed = line.trim_start();
        let bytes = trimmed.as_bytes();

        if let Some(rest) = trimmed.strip_prefix("let ").or_else(|| trimmed.strip_prefix("fn ")) {
            let (name, after) = leading_ident(rest);
            assign_user_ident(&mut map, &mut next_slot, name);
            if let Some(params) = after.trim_start().strip_prefix('(') {
                extract_paren_idents(params, &mut map, &mut next_slot);
            }
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("const ") {
            let (name, _) = leading_ident(rest);
            assign_user_ident(&mut map, &mut next_slot, name);
            if let Some(slot) = map.get_mut(name).filter(|slot| **slot < USER_CONST_OFFSET) {
                *slot += USER_CONST_OFFSET;
            }
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("for ") {
            assign_user_ident(&mut map, &mut next_slot, leading_ident(rest).0);
            continue;
        }

        let mut i = 0;
        let name_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; }
        if i > name_start {
            let name = &trimmed[name_start..i];
            let mut j = i;
            while j < bytes.len() && bytes[j] == b' ' { j += 1; }
            if j < bytes.len() {
                if bytes[j] == b'(' {
                    assign_user_ident(&mut map, &mut next_slot, name);
                    extract_paren_idents(&trimmed[j + 1..], &mut map, &mut next_slot);
                } else if bytes[j] == b'=' && (j + 1 >= bytes.len() || bytes[j + 1] != b'=') {
                    assign_user_ident(&mut map, &mut next_slot, name);
                }
            }
        }
    }

    map
}

fn leading_ident(rest: &str) -> (&str, &str) {
    let rest = rest.trim_start_matches(' ');
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
    rest.split_at(end)
}

fn assign_user_ident(map: &mut HashMap<String, u8>, slot: &mut u32, name: &str) {
    if name.is_empty()
        || is_cordial_keyword(name)
        || is_cordial_definition(name)
        || is_cordial_builtin(name)
        || is_cordial_type(name)
        || name == "pi"
        || name == "where"
        || name == "from"
        || name == "solve"
        || map.contains_key(name)
    {
        return;
    }
    let color_idx = ((*slot * USER_IDENT_HOP) % USER_IDENT_PALETTE_SIZE as u32) as u8;
    map.insert(name.to_string(), color_idx);
    *slot += 1;
}

fn extract_paren_idents(s: &str, map: &mut HashMap<String, u8>, slot: &mut u32) {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut depth: i32 = 1;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'(' => { depth += 1; i += 1; }
            b')' => { depth -= 1; i += 1; }
            b':' => {
                // skip type identifier following the colon.
                i += 1;
                while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') { i += 1; }
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; }
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; }
                assign_user_ident(map, slot, &s[start..i]);
            }
            _ => i += 1,
        }
    }
}

/// highlights a single eval-output line with the given rules into (range, kind) spans.
pub fn highlight_eval_spans(line: &str, rules: &SyntaxRules) -> Vec<(Range<usize>, u8)> {
    highlight_code_spans(line, &HashMap::new(), rules)
}

pub fn highlight_code_spans(line: &str, user_idents: &HashMap<String, u8>, rules: &SyntaxRules) -> Vec<(Range<usize>, u8)> {
    highlight_cordial(line, user_idents, rules, false)
        .into_iter()
        .map(|(r, SyntaxHighlight { kind, .. })| (r, kind))
        .collect()
}

pub fn words_drawn_as_types(line: &str) -> Vec<String> {
    highlight_eval_spans(line, &SyntaxRules::cordial())
        .into_iter()
        .filter(|(_, kind)| *kind == COR_TYPE_ANN)
        .map(|(range, _)| line[range].to_string())
        .collect()
}

fn highlight_cordial(line: &str, user_idents: &HashMap<String, u8>, rules: &SyntaxRules, starts_in_doc: bool) -> Vec<(Range<usize>, SyntaxHighlight)> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut spans: Vec<(Range<usize>, SyntaxHighlight)> = Vec::new();
    let mut i = 0;
    let mut naming = Naming::Nothing;

    if starts_in_doc {
        let close = line.find("\\\\\\").map(|at| at + 3).unwrap_or(len);
        spans.push((0..close, SyntaxHighlight::of(COR_COMMENT)));
        i = close;
    }

    // /= sigil green, | table suffix yellow, \ tree suffix red.
    let leading = line.len() - line.trim_start().len();
    if leading + 2 <= len && &bytes[leading..leading + 2] == b"/=" {
        spans.push((leading..leading + 2, SyntaxHighlight::of(COR_EVAL_SIGIL)));
        i = leading + 2;
        if i < len {
            let suffix_kind = match bytes[i] {
                b'|' => Some(COR_EVAL_TABLE_SUFFIX),
                b'\\' => Some(COR_EVAL_TREE_SUFFIX),
                _ => None,
            };
            if let Some(kind) = suffix_kind {
                spans.push((i..i + 1, SyntaxHighlight::of(kind)));
                i += 1;
            }
        }
    }

    while i < len {
        let c = bytes[i];

        // whitespace
        if c == b' ' || c == b'\t' || c == b'\r' {
            i += 1;
            continue;
        }

        if c == b'/' && i + 2 < len && bytes[i + 1] == b'/' && bytes[i + 2] == b'*' {
            let close = line[i + 3..].find("*//").map(|at| i + 3 + at + 3).unwrap_or(len);
            spans.push((i..close, SyntaxHighlight::of(COR_COMMENT)));
            i = close;
            continue;
        }

        if c == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let close = line[i + 2..].find("*/").map(|at| i + 2 + at + 2).unwrap_or(len);
            spans.push((i..close, SyntaxHighlight::of(COR_COMMENT)));
            i = close;
            continue;
        }

        if c == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            spans.push((i..len, SyntaxHighlight::of(COR_COMMENT)));
            break;
        }

        if c == b'\\' && i + 2 < len && bytes[i + 1] == b'\\' && bytes[i + 2] == b'\\' {
            let start = i;
            let close = line[i + 3..].find("\\\\\\").map(|at| i + 3 + at + 3).unwrap_or(len);
            spans.push((start..close, SyntaxHighlight::of(COR_COMMENT)));
            i = close;
            continue;
        }

        if c == b'\\' && i + 1 < len && bytes[i + 1] == b'\\' {
            let start = i;
            let close = line[i + 2..].find("\\\\").map(|at| i + 2 + at + 2).unwrap_or(len);
            spans.push((start..close, SyntaxHighlight::of(COR_COMMENT)));
            i = close;
            continue;
        }

        // string literal
        if c == b'"' {
            let start = i;
            i += 1;
            while i < len && bytes[i] != b'"' {
                if bytes[i] == b'\\' && i + 1 < len { i += 2; } else { i += 1; }
            }
            if i < len { i += 1; }
            spans.push((start..i, SyntaxHighlight::of(COR_STRING)));
            continue;
        }

        // @ cell reference
        if c == b'@' {
            spans.push((i..i + 1, SyntaxHighlight::of(COR_AT_SIGIL)));
            i += 1;
            let n1_start = i;
            while i < len && is_ident_byte(bytes[i]) { i += 1; }
            let n1_end = i;
            if i + 1 < len && bytes[i] == b':' && bytes[i + 1] == b':' {
                if n1_end > n1_start {
                    spans.push((n1_start..n1_end, SyntaxHighlight::of(COR_BLOCK_NAME)));
                }
                spans.push((i..i + 2, SyntaxHighlight::of(COR_COLON_COLON)));
                i += 2;
                let t_start = i;
                while i < len && is_ident_byte(bytes[i]) { i += 1; }
                if i > t_start {
                    spans.push((t_start..i, SyntaxHighlight::of(COR_TABLE_NAME)));
                }
            } else if n1_end > n1_start {
                spans.push((n1_start..n1_end, SyntaxHighlight::of(COR_TABLE_NAME)));
            }
            if i < len && bytes[i] == b':' {
                spans.push((i..i + 1, SyntaxHighlight::of(COR_REF_COLON)));
                i += 1;
                i = consume_cell_addr(bytes, i, &mut spans);
                if i < len && bytes[i] == b':' {
                    spans.push((i..i + 1, SyntaxHighlight::of(COR_REF_COLON)));
                    i += 1;
                    i = consume_cell_addr(bytes, i, &mut spans);
                }
            } else if i < len && bytes[i] == b'[' {
                spans.push((i..i + 1, SyntaxHighlight::of(COR_BRACKET)));
                i += 1;
                i = consume_cell_addr(bytes, i, &mut spans);
                if i < len && bytes[i] == b':' {
                    spans.push((i..i + 1, SyntaxHighlight::of(COR_REF_COLON)));
                    i += 1;
                    i = consume_cell_addr(bytes, i, &mut spans);
                }
                if i < len && bytes[i] == b']' {
                    spans.push((i..i + 1, SyntaxHighlight::of(COR_BRACKET)));
                    i += 1;
                }
            }
            continue;
        }

        // numeric literal
        if c.is_ascii_digit()
            || (c == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit())
        {
            let start = i;
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if rules.include_cordial {
                i += number_suffix(&line[i..]);
            }
            spans.push((start..i, SyntaxHighlight::of(COR_NUMBER)));
            continue;
        }

        // identifier: keyword / builtin / type-annotation / user-rainbow
        if is_ident_byte(c) && !c.is_ascii_digit() {
            let start = i;
            while i < len && is_ident_byte(bytes[i]) { i += 1; }
            let word = &line[start..i];
            let is_kw = (rules.include_cordial && is_cordial_keyword(word))
                || rules.extra_keywords.contains(word);
            let is_bi = (rules.include_cordial && is_cordial_builtin(word))
                || rules.extra_builtins.contains(word);
            let is_ty = (rules.include_cordial && is_cordial_type(word))
                || (rules.extra_types.contains(word) && last_token_is_colon(&spans));
            if rules.include_cordial && is_cordial_definition(word) {
                spans.push((start..i, SyntaxHighlight::of(COR_DEFINITION)));
                naming = match word {
                    "impl" => Naming::UntilBrace,
                    _ => Naming::One,
                };
            } else if is_kw {
                spans.push((start..i, SyntaxHighlight::of(COR_KEYWORD)));
            } else if naming != Naming::Nothing {
                spans.push((start..i, SyntaxHighlight::of(COR_TYPE_NAME)));
                if naming == Naming::One {
                    naming = Naming::Nothing;
                }
            } else if is_bi {
                spans.push((start..i, SyntaxHighlight::of(COR_BUILTIN_FN)));
            } else if is_ty {
                spans.push((start..i, SyntaxHighlight::of(COR_TYPE_ANN)));
            } else if let Some(&slot) = user_idents.get(word) {
                spans.push((start..i, SyntaxHighlight::of(USER_IDENT_BASE + slot)));
            }
            continue;
        }

        // :: namespace separator
        if c == b':' && i + 1 < len && bytes[i + 1] == b':' {
            spans.push((i..i + 2, SyntaxHighlight::of(COR_COLON_COLON)));
            i += 2;
            continue;
        }

        // plain colon (type annotation)
        if c == b':' {
            spans.push((i..i + 1, SyntaxHighlight::of(COR_REF_COLON)));
            i += 1;
            continue;
        }

        // brackets / parens / commas
        if matches!(c, b'(' | b')' | b'{' | b'}' | b'[' | b']' | b',') {
            if c == b'{' {
                naming = Naming::Nothing;
            }
            spans.push((i..i + 1, SyntaxHighlight::of(COR_BRACKET)));
            i += 1;
            continue;
        }

        // operator run
        if is_operator_byte(c) {
            let start = i;
            while i < len && is_operator_byte(bytes[i]) { i += 1; }
            spans.push((start..i, SyntaxHighlight::of(COR_OPERATOR)));
            continue;
        }

        i += 1;
    }

    spans
}

fn consume_cell_addr(
    bytes: &[u8],
    start: usize,
    spans: &mut Vec<(Range<usize>, SyntaxHighlight)>,
) -> usize {
    let mut i = start;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() { i += 1; }
    let letters_end = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() { i += 1; }
    if i > start && letters_end > start && i > letters_end {
        spans.push((start..i, SyntaxHighlight::of(COR_CELL_ADDR)));
    }
    i
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_operator_byte(b: u8) -> bool {
    matches!(b, b'+' | b'-' | b'*' | b'/' | b'%' | b'^'
        | b'=' | b'<' | b'>' | b'!' | b'~' | b'&' | b'|' | b'.')
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Naming {
    Nothing,
    One,
    UntilBrace,
}

fn is_cordial_keyword(w: &str) -> bool {
    matches!(w, "let" | "const" | "fn" | "if" | "else" | "while" | "for" | "in"
        | "return" | "use" | "enable" | "disable" | "is" | "true" | "false" | "and" | "or" | "not" | "xor"
        | "solve" | "where" | "from" | "pub")
}

fn is_cordial_definition(w: &str) -> bool {
    matches!(w, "Struct" | "struct" | "enum" | "trait" | "impl")
}

fn is_cordial_builtin(w: &str) -> bool {
    matches!(w,
        // math
        "sin" | "cos" | "tan" | "asin" | "acos" | "atan"
        | "atan2" | "hypot" | "pow" | "copysign" | "fmod"
        | "sqrt" | "abs" | "floor" | "ceil" | "round" | "ln" | "log"
        // text
        | "format" | "println"
        // collections
        | "len" | "range" | "push"
        // higher-order
        | "map" | "each" | "fold" | "reduce" | "all" | "any"
        | "filter" | "find" | "take_while" | "skip_while" | "inspect" | "tap"
        | "take" | "skip" | "drop" | "chunk" | "window"
        | "zip" | "flatten" | "flat_map"
        | "sort" | "sort_by" | "distinct" | "unique"
        | "delta" | "scan"
        // names from enable ring
        | "ring" | "iter" | "peek" | "history"
        // aggregates
        | "sum" | "avg" | "min" | "max" | "count" | "std_devp" | "std_devs"
        // random
        | "rand" | "seed"
        // constants
        | "pi"
    )
}

const NUMBER_TYPES: [&str; 17] = [
    "a64", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f16", "f32", "f64", "f128",
];

const TYPES: [&str; 22] = [
    "bool", "char", "str", "String", "Self", "Vec", "VecDeque", "Option", "Result", "Box", "Rc", "Arc", "Cell", "RefCell", "Mutex",
    "HashMap", "HashSet", "BTreeMap", "BTreeSet", "Range", "Complex", "ComplexArray",
];

fn is_cordial_type(word: &str) -> bool {
    NUMBER_TYPES.contains(&word) || TYPES.contains(&word)
}

fn number_suffix(rest: &str) -> usize {
    let end = rest.bytes().position(|b| !is_ident_byte(b)).unwrap_or(rest.len());
    let suffix = rest[..end].trim_start_matches('_');
    if NUMBER_TYPES.contains(&suffix) && suffix != "a64" { end } else { 0 }
}

fn last_token_is_colon(spans: &[(Range<usize>, SyntaxHighlight)]) -> bool {
    matches!(spans.last(), Some((_, h)) if h.kind == COR_REF_COLON)
}

pub(crate) fn heading_level(trimmed: &str) -> Option<usize> {
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() || bytes[0] != b'#' { return None; }
    let mut level = 0;
    while level < bytes.len() && bytes[level] == b'#' { level += 1; }
    if level > 3 { return None; }
    if level < bytes.len() && bytes[level] == b' ' {
        Some(level)
    } else {
        None
    }
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.len() < 3 { return false; }
    let first = trimmed.as_bytes()[0];
    if !matches!(first, b'-' | b'*' | b'_') { return false; }
    trimmed.bytes().all(|b| b == first || b == b' ')
}

#[derive(Clone, Copy, PartialEq)]
enum ListKind {
    Plain(usize),
    TaskOpen(usize),
    TaskDone(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TaskMarker {
    pub open: usize,
    pub close: usize,
    pub text_start: usize,
    pub checked: bool,
}

impl TaskMarker {
    pub fn toggled(&self, line: &str) -> String {
        let inner = &line[self.open + 1..self.close - 1];
        let replacement = if self.checked {
            if inner.is_empty() { String::new() } else { " ".repeat(inner.len()) }
        } else if inner.is_empty() {
            "x".to_string()
        } else {
            let mut s = "x".to_string();
            s.push_str(&" ".repeat(inner.len().saturating_sub(1)));
            s
        };
        format!("{}{}{}", &line[..self.open + 1], replacement, &line[self.close - 1..])
    }
}

pub fn task_marker(line: &str) -> Option<TaskMarker> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') { i += 1; }
    if !matches!(bytes.get(i), Some(b'-') | Some(b'*') | Some(b'+')) { return None; }
    i += 1;
    while i < bytes.len() && bytes[i] == b' ' { i += 1; }
    if bytes.get(i) != Some(&b'[') { return None; }
    let open = i;
    i += 1;
    let mut checked = false;
    while i < bytes.len() && bytes[i] != b']' {
        match bytes[i] {
            b'x' | b'X' => checked = true,
            b' ' => {}
            _ => return None,
        }
        i += 1;
    }
    if bytes.get(i) != Some(&b']') { return None; }
    let close = i + 1;
    let mut text_start = close;
    while text_start < bytes.len() && bytes[text_start] == b' ' { text_start += 1; }
    Some(TaskMarker { open, close, text_start, checked })
}

pub fn task_markers(text: &str) -> Vec<(usize, TaskMarker)> {
    let kinds: Vec<LineKind> = classify_document(text).into_iter().map(|cl| cl.kind).collect();
    let mut out = Vec::new();
    let mut in_fence = false;
    for (i, line) in text.split('\n').enumerate() {
        if kinds.get(i) != Some(&LineKind::Markdown) {
            in_fence = false;
            continue;
        }
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(t) = task_marker(line) {
            out.push((i, t));
        }
    }
    out
}

fn list_marker_info(trimmed: &str) -> Option<ListKind> {
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() { return None; }

    if matches!(bytes[0], b'-' | b'*' | b'+') {
        if let Some(t) = task_marker(trimmed) {
            return Some(match t.checked {
                true => ListKind::TaskDone(t.text_start),
                false => ListKind::TaskOpen(t.text_start),
            });
        }
        if bytes.get(1) == Some(&b' ') {
            return Some(ListKind::Plain(2));
        }
        return None;
    }

    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() { i += 1; }
    if i > 0 && i < bytes.len() && matches!(bytes[i], b'.' | b')')
        && bytes.get(i + 1) == Some(&b' ')
    {
        return Some(ListKind::Plain(i + 2));
    }
    None
}

fn parse_inline(text: &str, base: usize) -> Vec<(Range<usize>, SyntaxHighlight)> {
    let mut spans: Vec<(Range<usize>, SyntaxHighlight)> = inline_spans(text, base)
        .into_iter()
        .map(|(range, inline)| {
            let kind = match inline {
                Inline::Marker => MD_FORMAT_MARKER,
                Inline::Bold => MD_BOLD,
                Inline::Italic => MD_ITALIC,
                Inline::BoldItalic => MD_BOLD_ITALIC,
                Inline::Code => MD_INLINE_CODE,
                Inline::LinkText => MD_LINK_TEXT,
                Inline::LinkUrl => MD_LINK_URL,
                Inline::Note => MD_NOTE,
            };
            (range, SyntaxHighlight::of(kind))
        })
        .collect();
    spans.extend(style_tag_spans(text, base));
    spans
}

const STYLE_KEYWORDS: &[&str] = &["style", "rule", "table"];
const STYLE_SELECTORS: &[&str] = &["col", "row", "cell", "body", "header"];
const CSS_PROPERTY: u8 = 18;
const CSS_VALUE: u8 = 6;

fn highlight_style(line: &str) -> Vec<(Range<usize>, SyntaxHighlight)> {
    let bytes = line.as_bytes();
    let mut spans: Vec<(Range<usize>, SyntaxHighlight)> = Vec::new();
    let mut push = |range: Range<usize>, kind: u8| spans.push((range, SyntaxHighlight::of(kind)));
    let trimmed = line.trim();
    let mut css = !trimmed.starts_with(['"', '.', '_', '\\', '}'])
        && trimmed.contains(':')
        && !trimmed.contains("=>")
        && !STYLE_KEYWORDS.iter().any(|k| trimmed.starts_with(k));
    let mut css_depth = usize::from(css);
    let mut naming = false;
    let mut opens_css = false;
    let mut value = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let rest = &line[i..];
        if !css && rest.starts_with("//") {
            push(i..line.len(), COR_COMMENT);
            break;
        }
        if rest.starts_with("\\style") {
            push(i..i + 6, COR_KEYWORD);
            i += 6;
            continue;
        }
        if rest.starts_with("}\\") {
            push(i..i + 2, COR_BRACKET);
            i += 2;
            continue;
        }
        if b == b'"' {
            let end = line[i + 1..].find('"').map(|k| i + 1 + k + 1).unwrap_or(line.len());
            push(i..end, COR_STRING);
            i = end;
            continue;
        }
        if css {
            match b {
                b'}' => {
                    push(i..i + 1, COR_BRACKET);
                    css_depth = css_depth.saturating_sub(1);
                    css = css_depth > 0;
                    value = false;
                    i += 1;
                }
                b':' | b';' => {
                    push(i..i + 1, COR_OPERATOR);
                    value = b == b':';
                    i += 1;
                }
                b if b.is_ascii_whitespace() => i += 1,
                _ => {
                    let stop = line[i..].find([';', '}', ':']).map(|k| i + k).unwrap_or(line.len());
                    let end = match value {
                        true => stop,
                        false => i + line[i..stop].trim_end().len(),
                    };
                    let end = end.max(i + 1);
                    push(i..end, if value { CSS_VALUE } else { CSS_PROPERTY });
                    i = end;
                }
            }
            continue;
        }
        if b.is_ascii_digit() || b == b'-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let mut end = i + 1;
            while end < bytes.len()
                && (bytes[end].is_ascii_digit() || bytes[end] == b'.' && bytes.get(end + 1).is_some_and(u8::is_ascii_digit))
            {
                end += 1;
            }
            push(i..end, COR_NUMBER);
            let spaced = end + (line[end..].len() - line[end..].trim_start_matches([' ', '\t']).len());
            let unit: usize = line[spaced..]
                .chars()
                .take_while(|c| c.is_alphabetic() || "µ°%Ω²³".contains(*c))
                .map(char::len_utf8)
                .sum();
            if unit > 0 {
                push(spaced..spaced + unit, COR_TYPE_ANN);
                end = spaced + unit;
            }
            i = end;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let end = i + line[i..].bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count();
            let word = &line[i..end];
            let kind = if STYLE_KEYWORDS.contains(&word) {
                naming = true;
                opens_css = word == "style";
                COR_KEYWORD
            } else if naming {
                naming = false;
                COR_DEFINITION
            } else if STYLE_SELECTORS.contains(&word) {
                COR_BUILTIN_FN
            } else if word == "_" {
                COR_OPERATOR
            } else {
                COR_TYPE_NAME
            };
            push(i..end, kind);
            i = end;
            continue;
        }
        if let Some(op) = ["..=", "=>", "..", "()", "|", "+", ",", "*"].iter().find(|op| rest.starts_with(*op)) {
            push(i..i + op.len(), COR_OPERATOR);
            i += op.len();
            continue;
        }
        if matches!(b, b'{' | b'}' | b'(' | b')') {
            push(i..i + 1, COR_BRACKET);
            if b == b'{' && opens_css {
                opens_css = false;
                css = true;
                css_depth = 1;
            }
            naming = false;
            i += 1;
            continue;
        }
        i += rest.chars().next().map(char::len_utf8).unwrap_or(1);
    }
    spans
}

fn style_tag_spans(text: &str, base: usize) -> Vec<(Range<usize>, SyntaxHighlight)> {
    let tag = SyntaxHighlight::of(MD_STYLE_TAG);
    if style::block_tag(text).is_some() {
        let lead = text.len() - text.trim_start().len();
        return vec![(base + lead..base + text.trim_end().len(), tag)];
    }
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'`' | b'$' => i = style::skip_span(text, i),
            b'\\' => match style::scan_tag(text, i) {
                Some(found) => {
                    spans.push((base + found.range.start..base + found.content.start, tag));
                    spans.push((base + found.content.end..base + found.range.end, tag));
                    spans.extend(style_tag_spans(&text[found.content.clone()], base + found.content.start));
                    i = found.range.end;
                }
                None => i += 2,
            },
            _ => i += 1,
        }
    }
    spans
}

impl highlighter::Highlighter for SyntaxHighlighter {
    type Settings = SyntaxSettings;
    type Highlight = SyntaxHighlight;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, SyntaxHighlight)>;

    fn new(settings: &Self::Settings) -> Self {
        let mut h = SyntaxHighlighter {
            lang: settings.lang.clone(),
            line_kinds: Vec::new(),
            inline_doc_lines: Vec::new(),
            current_line: 0,
            line_decors: Vec::new(),
            user_idents: settings.user_idents.clone(),
            highlights: settings.highlights.clone(),
            rules: settings.rules.clone(),
            written: settings.written.clone(),
        };
        h.rebuild(&crate::editor::written::blanked(&settings.source, &settings.written));
        h
    }

    fn update(&mut self, new_settings: &Self::Settings) {
        self.lang = new_settings.lang.clone();
        self.user_idents = new_settings.user_idents.clone();
        self.rules = new_settings.rules.clone();
        self.highlights = new_settings.highlights.clone();
        self.written = new_settings.written.clone();
        self.rebuild(&crate::editor::written::blanked(&new_settings.source, &new_settings.written));
    }

    fn change_line(&mut self, line: usize) {
        self.current_line = self.current_line.min(line);
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        let ln = self.current_line;
        self.current_line += 1;

        if self.written.contains(&ln) {
            return vec![(0..line.len(), SyntaxHighlight::of(ACORD_WRITTEN))].into_iter();
        }

        let trimmed = line.trim_start();
        if trimmed.starts_with(RESULT_PREFIX) {
            return vec![(0..line.len(), SyntaxHighlight::of(EVAL_RESULT_KIND))].into_iter();
        }
        if trimmed.starts_with(ERROR_PREFIX) {
            return vec![(0..line.len(), SyntaxHighlight::of(EVAL_ERROR_KIND))].into_iter();
        }

        let is_pure_code = !self.lang.is_empty();

        if !is_pure_code && self.line_decors.get(ln) == Some(&LineDecor::FenceMarker) {
            return vec![(0..line.len(), SyntaxHighlight::of(MD_FENCE_MARKER))].into_iter();
        }

        if !is_pure_code && self.line_decors.get(ln) == Some(&LineDecor::CodeBlock) {
            return self.block_code(ln, line).into_iter();
        }

        if !is_pure_code
            && matches!(self.line_kinds.get(ln), Some(LineKind::Comment | LineKind::Doc))
        {
            return vec![(0..line.len(), SyntaxHighlight::of(COR_COMMENT))].into_iter();
        }

        let starts_in_doc = self.inline_doc_lines.get(ln).copied().unwrap_or(false);

        if !is_pure_code && self.rules.assume_cordial
        {
            return highlight_cordial(line, &self.user_idents, &self.rules, starts_in_doc).into_iter();
        }

        if !is_pure_code && self.line_kinds.get(ln) == Some(&LineKind::Style) {
            return highlight_style(line).into_iter();
        }

        if !is_pure_code
            && ln < self.line_kinds.len()
            && matches!(self.line_kinds[ln], LineKind::Cordial | LineKind::Eval)
        {
            return highlight_cordial(line, &self.user_idents, &self.rules, starts_in_doc).into_iter();
        }

        let is_markdown = !is_pure_code
            && ln < self.line_kinds.len()
            && self.line_kinds[ln] == LineKind::Markdown;

        if is_markdown {
            return self.highlight_markdown(line).into_iter();
        }

        self.spans_on(ln, line).into_iter()
    }

    fn current_line(&self) -> usize {
        self.current_line
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShownLine {
    pub text: String,
    pub spans: Vec<(Range<usize>, u8)>,
    pub hidden: Vec<Range<usize>>,
    pub decor: LineDecor,
}

pub fn shown_lines(source: &str, lang: &str, user_idents: HashMap<String, u8>, conceal: bool) -> Vec<ShownLine> {
    use highlighter::Highlighter as _;
    let settings = SyntaxSettings {
        lang: lang.to_string(),
        source: source.to_string(),
        written: Vec::new(),
        user_idents,
        rules: SyntaxRules::cordial(),
        highlights: Arc::new(BlockHighlights::of(source, lang, 0, &|_| highlight::Choice::Auto)),
    };
    let mut highlighter = SyntaxHighlighter::new(&settings);
    source
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            let spans = highlighter.highlight_line(line).map(|(range, SyntaxHighlight { kind, .. })| (range, kind)).collect();
            let hidden = match conceal {
                true => highlighter.line_marker_ranges(i, line),
                false => Vec::new(),
            };
            let decor = highlighter.line_decors.get(i).copied().unwrap_or(LineDecor::None);
            ShownLine { text: line.to_string(), spans, hidden, decor }
        })
        .collect()
}

pub fn line_fonts(source: &str, read_again_from: usize) -> Vec<String> {
    use highlighter::Highlighter as _;
    let settings = SyntaxSettings {
        lang: String::new(),
        source: source.to_string(),
        written: Vec::new(),
        user_idents: scan_user_idents_in(source),
        rules: SyntaxRules::cordial(),
        highlights: Arc::new(BlockHighlights::of(source, "", 0, &|_| highlight::Choice::Auto)),
    };
    let mut highlighter = SyntaxHighlighter::new(&settings);
    let lines: Vec<&str> = source.lines().collect();
    let shown_in = |spans: std::vec::IntoIter<(Range<usize>, SyntaxHighlight)>| {
        let mut families: Vec<String> = spans
            .map(|(_, highlight)| highlight.font(TEXT_FONT).unwrap_or(TEXT_FONT))
            .map(|font| match font.family {
                iced_wgpu::core::font::Family::Name(name) => name.to_string(),
                other => format!("{other:?}"),
            })
            .collect();
        families.dedup();
        match families.is_empty() {
            true => crate::fonts::TEXT.to_string(),
            false => families.join(" then "),
        }
    };
    let mut fonts: Vec<String> = lines.iter().map(|line| shown_in(highlighter.highlight_line(line))).collect();
    highlighter.change_line(read_again_from);
    for (at, line) in lines.iter().enumerate().skip(read_again_from) {
        fonts[at] = shown_in(highlighter.highlight_line(line));
    }
    fonts
}

pub fn highlight_color(kind: u8) -> Color {
    let p = palette::current();
    if USER_IDENT_KINDS.contains(&kind) {
        return match (kind - USER_IDENT_BASE) % USER_IDENT_PALETTE_SIZE {
            0 => p.red,
            1 => p.dark_green,
            2 => p.peach,
            3 => p.blue,
            4 => p.mauve,
            5 => p.teal,
            6 => p.yellow,
            7 => p.pink,
            _ => p.text,
        };
    }
    match kind {
        0  => p.mauve,
        1  => p.blue,
        2  => p.teal,
        3  => p.yellow,
        4  => p.yellow,
        5  => p.teal,
        6  => p.peach,
        7  => p.peach,
        8  => p.green,
        9  => p.peach,
        10 => p.overlay0,
        11 => p.text,
        12 => p.red,
        13 => p.flamingo,
        14 => p.sky,
        15 => p.overlay2,
        16 => p.overlay2,
        17 => p.overlay2,
        18 => p.blue,
        19 => p.mauve,
        20 => p.yellow,
        21 => p.teal,
        22 => p.red,
        23 => p.text,
        24 => p.green,
        25 => p.maroon,
        ACORD_WRITTEN => p.overlay0,
        COR_EVAL_SIGIL => p.green,
        COR_EVAL_TABLE_SUFFIX => p.yellow,
        COR_EVAL_TREE_SUFFIX => p.red,
        COR_AT_SIGIL => p.mauve,
        COR_COLON_COLON => p.flamingo,
        COR_REF_COLON => p.flamingo,
        COR_TABLE_NAME => p.blue,
        COR_BLOCK_NAME => p.lavender,
        COR_CELL_ADDR => p.yellow,
        COR_KEYWORD => p.mauve,
        COR_BUILTIN_FN => p.sky,
        COR_NUMBER => p.peach,
        COR_STRING => p.green,
        COR_COMMENT => p.overlay1,
        COR_OPERATOR => p.overlay2,
        COR_BRACKET => p.overlay2,
        COR_TYPE_ANN => p.yellow,
        COR_DEFINITION => p.sapphire,
        COR_TYPE_NAME => p.yellow,
        MD_HEADING_MARKER => p.overlay0,
        MD_H1 => p.rosewater,
        MD_H2 => p.peach,
        MD_H3 => p.yellow,
        MD_BOLD => p.text,
        MD_ITALIC => p.text,
        MD_INLINE_CODE => p.green,
        MD_FORMAT_MARKER => p.overlay0,
        MD_LINK_TEXT => p.blue,
        MD_LINK_URL => p.overlay1,
        MD_BLOCKQUOTE_MARKER => p.overlay0,
        MD_BLOCKQUOTE => p.sky,
        MD_LIST_MARKER => p.sky,
        MD_FENCE_MARKER => p.overlay0,
        MD_CODE_BLOCK => p.text,
        MD_HR => p.overlay1,
        MD_TASK_OPEN => p.overlay2,
        MD_TASK_DONE => p.green,
        MD_TASK_TEXT_DONE => p.overlay1,
        MD_NOTE => p.sapphire,
        MD_STYLE_TAG => p.pink,
        MD_BOLD_ITALIC => p.text,
        _  => p.text,
    }
}

pub fn highlight_font(kind: u8, base: Font) -> Option<Font> {
    match kind {
        _ if is_user_const(kind) => Some(Font { weight: Weight::Bold, ..base }),
        MD_HEADING_MARKER => Some(Font { weight: Weight::Bold, ..HEADING_FONT }),
        MD_H1 => Some(Font { weight: Weight::Black, ..HEADING_FONT }),
        MD_H2 => Some(Font { weight: Weight::Bold, ..HEADING_FONT }),
        MD_H3 => Some(Font { weight: Weight::Semibold, ..HEADING_FONT }),
        MD_BOLD => Some(Font { weight: Weight::Bold, ..TEXT_FONT }),
        MD_ITALIC => Some(Font { style: FontStyle::Italic, ..TEXT_FONT }),
        MD_BOLD_ITALIC => Some(Font { weight: Weight::Bold, style: FontStyle::Italic, ..TEXT_FONT }),
        MD_INLINE_CODE => Some(CODE_FONT),
        MD_FORMAT_MARKER => Some(TEXT_FONT),
        MD_BLOCKQUOTE => Some(Font { style: FontStyle::Italic, ..TEXT_FONT }),
        MD_FENCE_MARKER => Some(CODE_FONT),
        MD_CODE_BLOCK => Some(CODE_FONT),
        MD_TASK_DONE => Some(Font { weight: Weight::Bold, ..TEXT_FONT }),
        _ => None,
    }
}

pub fn compute_line_decors(source: &str) -> Vec<LineDecor> {
    let kinds: Vec<LineKind> = classify_document(source).into_iter().map(|cl| cl.kind).collect();
    decors_of(source, &kinds)
}

fn decors_of(source: &str, kinds: &[LineKind]) -> Vec<LineDecor> {
    let mut in_block = false;
    source
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            let trimmed = line.trim_start();
            let is_markdown = kinds.get(i) == Some(&LineKind::Markdown);
            match (in_block, trimmed.starts_with("```")) {
                (true, false) => LineDecor::CodeBlock,
                (true, true) => {
                    in_block = false;
                    LineDecor::FenceMarker
                }
                (false, true) if is_markdown => {
                    in_block = true;
                    LineDecor::FenceMarker
                }
                _ if !is_markdown => LineDecor::None,
                _ if is_horizontal_rule(trimmed) => LineDecor::HorizontalRule,
                _ if trimmed.starts_with("> ") || trimmed == ">" => LineDecor::Blockquote,
                _ => LineDecor::None,
            }
        })
        .collect()
}

#[cfg(test)]
mod definitions {
    use super::*;
    use iced_wgpu::core::text::highlighter::Highlighter as _;

    const NOTE: &str = "trait Speed {\n}\nStruct Specs {\n}\nimpl table for Specs {\n}\nfor x in xs {\n}\npub Struct P {\n}";

    fn drawn(source: &str) -> Vec<Vec<(Range<usize>, u8)>> {
        let settings = SyntaxSettings {
            lang: String::new(),
            source: source.to_string(),
            written: Vec::new(),
            user_idents: Default::default(),
            rules: SyntaxRules::cordial(),
            highlights: BlockHighlights::none(),
        };
        let mut highlighter = SyntaxHighlighter::new(&settings);
        source.split('\n').map(|line| highlighter.highlight_line(line).map(|(range, h)| (range, h.kind)).collect()).collect()
    }

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[test]
    fn a_definition_keyword_and_the_names_it_brings_have_colours_of_their_own() {
        let lines = drawn(NOTE);
        is(lines[0].clone(), vec![(0..5, COR_DEFINITION), (6..11, COR_TYPE_NAME), (12..13, COR_BRACKET)], "trait Speed {")
            .expect("trait is a definition and Speed the type it names");
        is(lines[2].clone(), vec![(0..6, COR_DEFINITION), (7..12, COR_TYPE_NAME), (13..14, COR_BRACKET)], "Struct Specs {")
            .expect("Struct is a definition and Specs the type it names");
        is(
            lines[4].clone(),
            vec![(0..4, COR_DEFINITION), (5..10, COR_TYPE_NAME), (11..14, COR_KEYWORD), (15..20, COR_TYPE_NAME), (21..22, COR_BRACKET)],
            "impl table for Specs {",
        )
        .expect("impl is a definition, both names are types, and for keeps the keyword colour");
        is(lines[8].clone(), vec![(0..3, COR_KEYWORD), (4..10, COR_DEFINITION), (11..12, COR_TYPE_NAME), (13..14, COR_BRACKET)], "pub Struct P {")
            .expect("pub keeps the keyword colour in front of a definition");
        is(drawn("struct Specs {\n}")[0].clone(), vec![(0..6, COR_DEFINITION), (7..12, COR_TYPE_NAME), (13..14, COR_BRACKET)], "struct Specs {")
            .expect("struct in lowercase is the same definition");
    }

    #[test]
    fn for_in_a_loop_keeps_the_keyword_colour_and_names_no_type() {
        is(drawn(NOTE)[6].clone(), vec![(0..3, COR_KEYWORD), (6..8, COR_KEYWORD), (12..13, COR_BRACKET)], "for x in xs {")
            .expect("a loop's for is a keyword and the names in a loop are not types");
    }
}

#[cfg(test)]
mod italics {
    use super::*;
    use iced_wgpu::core::text::highlighter::Highlighter as _;

    fn italic_glyphs(line: &str) -> Vec<usize> {
        let settings = SyntaxSettings {
            lang: String::new(),
            source: line.to_string(),
            written: Vec::new(),
            user_idents: Default::default(),
            rules: SyntaxRules::cordial(),
            highlights: BlockHighlights::none(),
        };
        let mut highlighter = SyntaxHighlighter::new(&settings);
        let base = iced_graphics::text::to_attributes(TEXT_FONT);
        let mut attrs = cosmic_text::AttrsList::new(&base);
        for (range, highlight) in highlighter.highlight_line(line) {
            if let Some(font) = highlight_font(highlight.kind, TEXT_FONT) {
                attrs.add_span(range, &iced_graphics::text::to_attributes(font));
            }
        }
        crate::fonts::install();
        let mut system = iced_graphics::text::font_system().write().expect("the font system lock");
        let system = system.raw();
        let mut buffer = cosmic_text::Buffer::new(system, cosmic_text::Metrics::new(14.0, 18.2));
        buffer.set_text(system, line, &base, cosmic_text::Shaping::Advanced, None);
        buffer.lines[0].set_attrs_list(attrs);
        buffer.shape_until_scroll(system, false);
        let italic = |id| system.db().face(id).is_some_and(|face| face.style == cosmic_text::fontdb::Style::Italic);
        buffer.layout_runs().flat_map(|run| run.glyphs.iter()).filter(|glyph| italic(glyph.font_id)).map(|glyph| glyph.start).collect()
    }

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[test]
    fn an_italic_word_inside_brackets_is_drawn_italic_and_its_brackets_are_not() {
        is(italic_glyphs("world (*Wowzers!*) and w"), (7..17).collect(), "the glyphs set in the italic face, `(*Wowzers!*)` at byte 6")
            .expect("everything from the opening star to the closing one is italic, and neither bracket is");
        is(italic_glyphs("world (Wowzers!) and w"), Vec::new(), "the same line with no stars")
            .expect("with no markers nothing is italic");
    }
}

#[cfg(test)]
mod block_highlight_tests {
    use super::*;

    const NOTE: &str = "text before\n```html\n<p>x</p>\n<style>/* a\nb */</style>\n```\n```markdown\n<style>p{}</style>\n```\n";

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[test]
    fn a_section_in_a_fenced_block_is_found_on_its_line_of_the_note() {
        let found = BlockHighlights::of(NOTE, "", 0, &|_| highlight::Choice::Auto);
        is(
            found.sections.iter().map(|s| (s.line, s.detected)).collect::<Vec<_>>(),
            vec![(3, "css")],
            "the sections of a note with a style in an html fence and another in a markdown fence",
        )
        .expect("the html fence's style is a section on the note's own line, and a fence in a language with no grammar finds none");
    }

    #[test]
    fn a_span_across_lines_is_split_at_each_line_end() {
        let found = BlockHighlights::of(NOTE, "", 0, &|_| highlight::Choice::Auto);
        let comment = 10;
        let kinds = |line: usize| found.line(line).iter().map(|(r, h)| (r.clone(), h.kind)).collect::<Vec<_>>();
        is(
            (kinds(3).last().cloned(), kinds(4).first().cloned()),
            (Some((7..11, comment)), Some((0..4, comment))),
            "the comment's piece at the end of its first line, then at the start of its second",
        )
        .expect("a comment over two lines is drawn on each line up to the line's end, never across the newline");
    }
}

#[cfg(test)]
mod rainbow_tests {
    use super::*;

    const MARGIN: f32 = 0.05;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
    }

    fn distance(a: Color, b: Color) -> f32 {
        let (a, b) = (crate::oklab::to_oklab(a), crate::oklab::to_oklab(b));
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    fn rainbow() -> Vec<Color> {
        (0..USER_IDENT_PALETTE_SIZE).map(|slot| highlight_color(USER_IDENT_BASE + slot)).collect()
    }

    fn slots_reading_as_strings(slots: &[Color]) -> Vec<usize> {
        let string = highlight_color(COR_STRING);
        slots.iter().enumerate().filter(|(_, slot)| distance(**slot, string) < MARGIN).map(|(at, _)| at).collect()
    }

    #[test]
    fn no_rainbow_colour_reads_as_a_string() {
        for theme in ["kicad", "latte"] {
            crate::palette::set_theme(theme);
            is(slots_reading_as_strings(&rainbow()), vec![], &format!("{theme}'s rainbow slots within {MARGIN} of its string colour"))
                .expect("every rainbow colour stands apart from strings, so a variable concatenated onto one still reads as a variable");

            let mut with_string_green = rainbow();
            with_string_green[1] = crate::palette::current().green;
            is(slots_reading_as_strings(&with_string_green), vec![], &format!("{theme}'s rainbow with the string's own green in slot 1"))
                .expect_err("the string's own green in the rainbow reads as part of the string");
        }
    }
}

#[cfg(test)]
mod constant_tests {
    use super::*;

    #[test]
    fn a_constant_takes_its_rainbow_colour_in_bold_and_a_variable_keeps_its_font() {
        let source = "const K1: f64 = 2.34\nlet mu = 4\nfn scaled(n) {\n    const K2 = 2\n    K1 * n\n}";
        let idents = scan_user_idents_in(source);
        let spans = highlight_code_spans("K1 * mu + K2 * n", &idents, &SyntaxRules::cordial());
        let kinds: Vec<u8> = spans.iter().filter(|(_, kind)| USER_IDENT_KINDS.contains(kind)).map(|(_, kind)| *kind).collect();
        let fonts: Vec<Option<Font>> = kinds.iter().map(|&kind| highlight_font(kind, CODE_FONT)).collect();
        let bold = Some(Font { weight: Weight::Bold, ..CODE_FONT });
        assert_eq!(fonts, [bold, None, bold, None]);
        let colours: Vec<Color> = kinds.iter().map(|&kind| highlight_color(kind)).collect();
        assert_eq!(colours, [0, 1, 4, 3].map(rainbow_color));
    }
}

#[cfg(test)]
mod task_tests {
    use super::*;

    #[test]
    fn every_spelling_of_an_empty_box_is_a_task() {
        for line in ["-[]", "- []", "-[ ]", "- [ ]", "*[]", "+ [ ]", "  - [ ] indented"] {
            let m = task_marker(line).unwrap_or_else(|| panic!("{line:?} is a task"));
            assert!(!m.checked, "{line:?}");
            assert_eq!(&line[m.open..m.close], &line[m.open..m.close]);
            assert!(line[m.open..m.close].starts_with('['));
            assert!(line[m.open..m.close].ends_with(']'));
        }
    }

    #[test]
    fn every_spelling_of_a_filled_box_is_done() {
        for line in ["-[x]", "- [x]", "-[X]", "- [X] done", "* [x]", "+[x]"] {
            let m = task_marker(line).unwrap_or_else(|| panic!("{line:?} is a task"));
            assert!(m.checked, "{line:?}");
        }
    }

    #[test]
    fn a_plain_bullet_is_not_a_task() {
        for line in ["- item", "* item", "1. item", "text", "-", "- [oops] no"] {
            assert!(task_marker(line).is_none(), "{line:?}");
        }
    }

    #[test]
    fn text_start_skips_the_space_after_the_box() {
        let m = task_marker("- [ ] buy resistors").unwrap();
        assert_eq!(&"- [ ] buy resistors"[m.text_start..], "buy resistors");
        let tight = task_marker("-[]tight").unwrap();
        assert_eq!(&"-[]tight"[tight.text_start..], "tight");
    }

    #[test]
    fn toggling_preserves_the_authors_spelling() {
        for (line, want) in [
            ("- [ ] a", "- [x] a"),
            ("-[] a", "-[x] a"),
            ("- [] a", "- [x] a"),
            ("-[ ] a", "-[x] a"),
        ] {
            let m = task_marker(line).unwrap();
            assert_eq!(m.toggled(line), want, "{line:?}");
        }
        for (line, want) in [
            ("- [x] a", "- [ ] a"),
            ("-[x] a", "-[ ] a"),
            ("- [X] a", "- [ ] a"),
        ] {
            let m = task_marker(line).unwrap();
            assert_eq!(m.toggled(line), want, "{line:?}");
        }
    }

    #[test]
    fn toggling_twice_returns_the_original() {
        for line in ["- [ ] a", "- [x] a", "-[ ] a", "-[x] a", "  * [ ] a"] {
            let once = task_marker(line).unwrap().toggled(line);
            let twice = task_marker(&once).unwrap().toggled(&once);
            assert_eq!(twice, line, "{line:?} -> {once:?} -> {twice:?}");
        }
    }

    #[test]
    fn the_tightest_spelling_widens_once_and_then_holds() {
        let once = task_marker("-[] a").unwrap().toggled("-[] a");
        assert_eq!(once, "-[x] a");
        let twice = task_marker(&once).unwrap().toggled(&once);
        assert_eq!(twice, "-[ ] a");
        let thrice = task_marker(&twice).unwrap().toggled(&twice);
        assert_eq!(thrice, "-[x] a");
    }

    #[test]
    fn a_checkbox_inside_a_fence_is_not_a_task() {
        let text = "- [ ] real\n```\n- [ ] fenced\n```\n- [x] also real\n";
        let found = task_markers(text);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].0, 0);
        assert_eq!(found[1].0, 4);
        assert!(found[1].1.checked);
    }

    fn highlighter() -> SyntaxHighlighter {
        use iced_wgpu::core::text::Highlighter;
        SyntaxHighlighter::new(&SyntaxSettings {
            lang: "markdown".to_string(),
            source: String::new(),
            written: Vec::new(),
            user_idents: HashMap::new(),
            rules: SyntaxRules::cordial(),
            highlights: BlockHighlights::none(),
        })
    }

    #[test]
    fn a_done_item_greys_its_text_and_an_open_one_does_not() {
        let done = highlighter().highlight_markdown("- [x] done");
        assert!(
            done.iter().any(|(_, h)| h.kind == MD_TASK_TEXT_DONE),
            "{done:?}"
        );
        let open = highlighter().highlight_markdown("- [ ] open");
        assert!(
            !open.iter().any(|(_, h)| h.kind == MD_TASK_TEXT_DONE),
            "{open:?}"
        );
    }

    #[test]
    fn a_tight_task_marker_still_colours_as_a_task() {
        let done = highlighter().highlight_markdown("-[x] done");
        assert!(done.iter().any(|(_, h)| h.kind == MD_TASK_DONE), "{done:?}");
        let open = highlighter().highlight_markdown("-[] open");
        assert!(open.iter().any(|(_, h)| h.kind == MD_TASK_OPEN), "{open:?}");
    }
}

#[cfg(test)]
mod inline_doc_tests {
    use super::*;

    fn kinds_of(line: &str) -> Vec<(String, u8)> {
        highlight_eval_spans(line, &SyntaxRules::cordial())
            .into_iter()
            .map(|(range, kind)| (line[range].to_string(), kind))
            .collect()
    }

    #[test]
    fn an_inline_doc_is_one_doc_span_whatever_words_it_holds() {
        assert_eq!(
            kinds_of("fn f(n \\\\ count for it \\\\) {"),
            vec![
                ("fn".to_string(), COR_KEYWORD),
                ("(".to_string(), COR_BRACKET),
                ("\\\\ count for it \\\\".to_string(), COR_COMMENT),
                (")".to_string(), COR_BRACKET),
                ("{".to_string(), COR_BRACKET),
            ],
        );
    }

    #[test]
    fn the_same_words_outside_a_doc_are_code() {
        assert_eq!(
            kinds_of("for it in xs"),
            vec![("for".to_string(), COR_KEYWORD), ("in".to_string(), COR_KEYWORD)],
        );
    }

    #[test]
    fn pub_is_a_keyword() {
        assert_eq!(kinds_of("pub fn"), vec![("pub".to_string(), COR_KEYWORD), ("fn".to_string(), COR_KEYWORD)]);
    }
}

#[cfg(test)]
mod block_forms_tests {
    use super::*;

    fn drawn(source: &str) -> Vec<Vec<(String, u8)>> {
        shown_lines(source, "", HashMap::new(), false)
            .into_iter()
            .map(|line| {
                let text = line.text;
                line.spans.into_iter().map(|(range, kind)| (text[range].to_string(), kind)).collect()
            })
            .collect()
    }

    #[test]
    fn a_block_comment_is_drawn_as_one_comment() {
        assert_eq!(drawn("/* note */")[0], vec![("/* note */".to_string(), COR_COMMENT)]);
    }

    #[test]
    fn the_same_words_without_the_markers_are_prose() {
        assert_eq!(drawn("note"), vec![Vec::new()]);
    }

    #[test]
    fn a_block_doc_and_its_body_are_drawn_as_comment() {
        let lines = drawn("//* Adds two numbers.\nIt takes any two.\n*//\nlet x = 5");
        assert_eq!(lines[0], vec![("//* Adds two numbers.".to_string(), COR_COMMENT)]);
        assert_eq!(lines[1], vec![("It takes any two.".to_string(), COR_COMMENT)]);
        assert_eq!(lines[2], vec![("*//".to_string(), COR_COMMENT)]);
    }

    #[test]
    fn a_multiline_inline_doc_is_one_comment_span() {
        assert_eq!(
            drawn("\\\\\\ count \\\\\\")[0],
            vec![("\\\\\\ count \\\\\\".to_string(), COR_COMMENT)],
        );
    }

    #[test]
    fn the_same_words_without_the_doc_are_not_a_comment() {
        assert_eq!(drawn("count")[0], Vec::new());
    }

    #[test]
    fn a_multiline_inline_doc_is_comment_on_every_line_it_touches() {
        let source = concat!("let x = 1 ", r"\\\ note", "\n", r"that goes on \\\", "\n", "let y = 2");
        assert_eq!(drawn(source)[1], vec![(r"that goes on \\\".to_string(), COR_COMMENT)]);
        assert_eq!(drawn("let x = 1\nthat goes on\nlet y = 2")[1], Vec::new());
    }
}

#[cfg(test)]
mod style_block_tests {
    use super::*;
    use iced_wgpu::core::text::Highlighter;

    fn kinds(source: &str) -> Vec<Vec<(String, u8)>> {
        let mut h = SyntaxHighlighter::new(&SyntaxSettings {
            lang: String::new(),
            source: source.to_string(),
            written: Vec::new(),
            user_idents: HashMap::new(),
            rules: SyntaxRules::cordial(),
            highlights: BlockHighlights::none(),
        });
        source
            .split('\n')
            .map(|line| h.highlight_line(line).map(|(r, k)| (line[r].to_string(), k.kind)).collect())
            .collect()
    }

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    const RULE: &str = "    rule status { \"[x]\" | ..1 GHz => Bad, }";

    #[test]
    fn a_rule_inside_a_style_block_reads_in_cordial_s_own_kinds_and_the_same_words_outside_are_prose() {
        let inside = kinds(&format!("\\style {{\n{RULE}\n}}\\"));
        let s = |t: &str| t.to_string();
        is(
            inside[1].clone(),
            vec![
                (s("rule"), COR_KEYWORD),
                (s("status"), COR_DEFINITION),
                (s("{"), COR_BRACKET),
                (s("\"[x]\""), COR_STRING),
                (s("|"), COR_OPERATOR),
                (s(".."), COR_OPERATOR),
                (s("1"), COR_NUMBER),
                (s("GHz"), COR_TYPE_ANN),
                (s("=>"), COR_OPERATOR),
                (s("Bad"), COR_TYPE_NAME),
                (s(","), COR_OPERATOR),
                (s("}"), COR_BRACKET),
            ],
            "a rule line between `\\style {` and `}\\`",
        )
        .expect("keyword, its name, the token, the range with its unit, and the style it names");
        is(kinds(RULE)[0].iter().any(|(_, k)| *k == COR_KEYWORD), false, "the same line with no block around it")
            .expect("outside a style block the words are prose, not syntax");
    }

    #[test]
    fn a_style_s_body_reads_as_css_properties_and_values() {
        let lines = kinds("\\style {\n    style Good { background: #45e08b; }\n}\\");
        let css: Vec<(String, u8)> = lines[1].iter().filter(|(_, k)| matches!(*k, CSS_PROPERTY | CSS_VALUE)).cloned().collect();
        is(
            css,
            vec![("background".to_string(), CSS_PROPERTY), ("#45e08b".to_string(), CSS_VALUE)],
            "a one-line style",
        )
        .expect("the declaration's property and its value");
    }

    #[test]
    fn a_style_tag_in_prose_marks_its_delimiters_and_leaves_its_words() {
        let line = "is \\Bad{really slow}\\ here";
        let tags: Vec<String> = kinds(line)[0].iter().filter(|(_, k)| *k == MD_STYLE_TAG).map(|(t, _)| t.clone()).collect();
        is(tags, vec!["\\Bad{".to_string(), "}\\".to_string()], "an inline tag").expect("only the delimiters are the tag");
    }
}
