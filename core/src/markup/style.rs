use std::collections::HashMap;
use std::ops::Range;

use super::css::Look;
use super::Mark;

type Target = Vec<String>;

enum Pattern {
    Any,
    Token(String),
    Span { lo: Option<(f64, String)>, hi: Option<(f64, String)>, hi_inclusive: bool },
}

struct RuleArm {
    patterns: Vec<Pattern>,
    target: Target,
}

#[derive(Clone)]
enum Key {
    Name(String),
    Index(usize),
}

#[derive(Clone)]
enum Selector {
    Col(Key),
    Row(Key),
    Cell(Key, Key),
    Body,
    Header,
}

#[derive(Clone)]
pub struct TableArm {
    selector: Selector,
    target: Target,
}

#[derive(Default)]
pub struct Styles {
    looks: HashMap<String, Look>,
    rules: HashMap<String, Vec<RuleArm>>,
    tables: HashMap<String, Vec<TableArm>>,
}

fn is_ident_start(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphabetic()
}

fn is_ident_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

fn is_unit_char(c: char) -> bool {
    c.is_alphabetic() || "µ°%Ω²³".contains(c)
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }

    fn ws(&mut self) {
        loop {
            let rest = self.rest();
            let trimmed = rest.trim_start();
            self.i += rest.len() - trimmed.len();
            if !trimmed.starts_with("//") {
                return;
            }
            self.i += trimmed.find('\n').map(|nl| nl + 1).unwrap_or(trimmed.len());
        }
    }

    fn lit(&mut self, t: &str) -> bool {
        self.ws();
        let found = self.rest().starts_with(t);
        if found {
            self.i += t.len();
        }
        found
    }

    fn ident(&mut self) -> Option<String> {
        self.ws();
        let bytes = self.rest().as_bytes();
        if !bytes.first().is_some_and(|&b| is_ident_start(b)) {
            return None;
        }
        let len = bytes.iter().take_while(|&&b| is_ident_byte(b)).count();
        let id = self.rest()[..len].to_string();
        self.i += len;
        Some(id)
    }

    fn string(&mut self) -> Option<String> {
        self.ws();
        let body = self.rest().strip_prefix('"')?;
        let mut out = String::new();
        let mut chars = body.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '\\' => out.extend(chars.next().map(|(_, escaped)| escaped)),
                '"' => {
                    self.i += 1 + at + 1;
                    return Some(out);
                }
                c => out.push(c),
            }
        }
        None
    }

    fn number(&mut self) -> Option<f64> {
        self.ws();
        let len = number_len(self.rest())?;
        let value = self.rest()[..len].parse().ok()?;
        self.i += len;
        Some(value)
    }

    fn unit(&mut self) -> String {
        let rest = self.rest();
        let spaced = rest.trim_start_matches([' ', '\t']);
        let unit_len: usize = spaced.chars().take_while(|&c| is_unit_char(c)).map(char::len_utf8).sum();
        if unit_len == 0 {
            return String::new();
        }
        self.i += rest.len() - spaced.len() + unit_len;
        spaced[..unit_len].to_string()
    }

    fn brace_body(&mut self) -> Option<&'a str> {
        if !self.lit("{") {
            return None;
        }
        let start = self.i;
        let bytes = self.s.as_bytes();
        let mut depth = 1;
        let mut j = start;
        while j < bytes.len() {
            match bytes[j] {
                quote @ (b'"' | b'\'') => {
                    if let Some(k) = self.s[j + 1..].find(quote as char) {
                        j += k + 1;
                    }
                }
                b'/' if self.s[j..].starts_with("/*") => {
                    if let Some(k) = self.s[j + 2..].find("*/") {
                        j += k + 3;
                    }
                }
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        self.i = j + 1;
                        return Some(&self.s[start..j]);
                    }
                }
                _ => {}
            }
            j += 1;
        }
        None
    }

    fn skip_item(&mut self) {
        match self.rest().find('{') {
            Some(open) => {
                self.i += open;
                if self.brace_body().is_none() {
                    self.i = self.s.len();
                }
            }
            None => self.i = self.s.len(),
        }
    }

    fn target(&mut self) -> Option<Target> {
        if self.lit("()") {
            return Some(Vec::new());
        }
        let mut names = vec![self.ident()?];
        while self.lit("+") {
            names.push(self.ident()?);
        }
        Some(names)
    }

    fn pattern(&mut self) -> Option<Pattern> {
        if self.lit("_") {
            return Some(Pattern::Any);
        }
        let save = self.i;
        if let Some(token) = self.string() {
            if !token.is_empty() {
                return Some(Pattern::Token(token));
            }
            self.i = save;
        }
        let mut lo = None;
        if !self.lit("..") {
            let v = self.number()?;
            lo = Some((v, self.unit()));
            if !self.lit("..") {
                return Some(Pattern::Span { hi: lo.clone(), lo, hi_inclusive: true });
            }
        }
        self.ws();
        let mut hi_inclusive = false;
        if self.rest().starts_with('=') && !self.rest().starts_with("=>") {
            self.i += 1;
            hi_inclusive = true;
        }
        let save = self.i;
        let mut hi = None;
        match self.number() {
            Some(v) => hi = Some((v, self.unit())),
            None => {
                self.i = save;
                if hi_inclusive || lo.is_none() {
                    return None;
                }
            }
        }
        if let (Some((_, lo_unit)), Some((_, hi_unit))) = (&mut lo, &mut hi) {
            if lo_unit.is_empty() {
                lo_unit.clone_from(hi_unit);
            } else if hi_unit.is_empty() {
                hi_unit.clone_from(lo_unit);
            }
        }
        Some(Pattern::Span { lo, hi, hi_inclusive })
    }

    fn rule_arms(&mut self) -> Option<Vec<RuleArm>> {
        if !self.lit("{") {
            return None;
        }
        let mut arms = Vec::new();
        loop {
            if self.lit("}") {
                return Some(arms);
            }
            let mut patterns = vec![self.pattern()?];
            while self.lit("|") {
                patterns.push(self.pattern()?);
            }
            if !self.lit("=>") {
                return None;
            }
            arms.push(RuleArm { patterns, target: self.target()? });
            self.lit(",");
        }
    }

    fn key(&mut self) -> Option<Key> {
        if let Some(name) = self.string() {
            return Some(Key::Name(name));
        }
        let v = self.number()?;
        (v >= 1.0 && v.fract() == 0.0).then_some(Key::Index(v as usize))
    }

    fn table_arms(&mut self) -> Option<Vec<TableArm>> {
        if !self.lit("{") {
            return None;
        }
        let mut arms = Vec::new();
        loop {
            if self.lit("}") {
                return Some(arms);
            }
            let selector = match self.ident()?.as_str() {
                "col" => Selector::Col(self.key()?),
                "row" => Selector::Row(self.key()?),
                "cell" => {
                    if !self.lit("(") {
                        return None;
                    }
                    let row = self.key()?;
                    if !self.lit(",") {
                        return None;
                    }
                    let col = self.key()?;
                    if !self.lit(")") {
                        return None;
                    }
                    Selector::Cell(row, col)
                }
                "body" => Selector::Body,
                "header" => Selector::Header,
                _ => return None,
            };
            if !self.lit("=>") {
                return None;
            }
            arms.push(TableArm { selector, target: self.target()? });
            self.lit(",");
        }
    }
}

fn number_len(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = usize::from(bytes.first() == Some(&b'-'));
    let digits = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let whole = digits(i);
    i += whole;
    if bytes.get(i) == Some(&b'.') && digits(i + 1) > 0 {
        i += 1 + digits(i + 1);
    } else if whole == 0 {
        return None;
    }
    Some(i)
}

const SI_PREFIXES: &[(&str, f64)] = &[
    ("da", 1e1), ("Y", 1e24), ("Z", 1e21), ("E", 1e18), ("P", 1e15),
    ("T", 1e12), ("G", 1e9), ("M", 1e6), ("k", 1e3), ("h", 1e2),
    ("d", 1e-1), ("c", 1e-2), ("m", 1e-3), ("µ", 1e-6), ("μ", 1e-6),
    ("u", 1e-6), ("n", 1e-9), ("p", 1e-12), ("f", 1e-15), ("a", 1e-18),
];

fn unit_splits(unit: &str) -> Vec<(f64, &str)> {
    let mut out = vec![(1.0, unit)];
    for (prefix, factor) in SI_PREFIXES {
        if unit.len() > prefix.len() && let Some(base) = unit.strip_prefix(prefix) {
            out.push((*factor, base));
        }
    }
    out
}

fn convert(v: f64, from: &str, to: &str) -> Option<f64> {
    if to.is_empty() || from == to {
        return Some(v);
    }
    if from.is_empty() {
        return None;
    }
    for (from_factor, from_base) in unit_splits(from) {
        for (to_factor, to_base) in unit_splits(to) {
            if !from_base.is_empty() && from_base.to_lowercase() == to_base.to_lowercase() {
                return Some(v * from_factor / to_factor);
            }
        }
    }
    None
}

fn in_span(lo: &Option<(f64, String)>, hi: &Option<(f64, String)>, hi_inclusive: bool, v: f64, unit: &str) -> bool {
    if let Some((lo, lo_unit)) = lo {
        match convert(v, unit, lo_unit) {
            Some(lv) if lv >= *lo => {}
            _ => return false,
        }
    }
    if let Some((hi, hi_unit)) = hi {
        match convert(v, unit, hi_unit) {
            Some(hv) if hv < *hi || hv == *hi && hi_inclusive => {}
            _ => return false,
        }
    }
    true
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

pub fn first_number(s: &str) -> Option<(f64, String)> {
    let bytes = s.as_bytes();
    for start in 0..bytes.len() {
        if !s.is_char_boundary(start) || start > 0 && (is_word_byte(bytes[start - 1]) || bytes[start - 1] == b'.') {
            continue;
        }
        let negative = bytes[start] == b'-';
        let digits_at = start + usize::from(negative);
        if !bytes.get(digits_at).is_some_and(u8::is_ascii_digit) {
            continue;
        }
        let run = |from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
        let lead = run(digits_at);
        let mut end = digits_at + lead;
        let mut grouped = digits_at + lead.min(3);
        let mut groups = 0;
        while lead <= 3 && bytes.get(grouped) == Some(&b',') && run(grouped + 1) == 3 {
            grouped += 4;
            groups += 1;
        }
        if groups > 0 && lead <= 3 {
            end = grouped;
        }
        if bytes.get(end) == Some(&b'.') && run(end + 1) > 0 {
            end += 1 + run(end + 1);
        }
        let value: f64 = s[start..end].replace(',', "").parse().ok()?;
        let after = s[end..].trim_start_matches([' ', '\t']);
        let unit: String = after.chars().take_while(|&c| is_unit_char(c)).collect();
        return Some((value, unit));
    }
    None
}

fn token_match_len(text: &str, token: &str) -> Option<usize> {
    let mut at = 0;
    let skip_space = |at: usize| at + (text[at..].len() - text[at..].trim_start().len());
    for t in token.chars() {
        if matches!(t, ']' | ')' | '}') {
            at = skip_space(at);
        }
        let c = text[at..].chars().next()?;
        let same = match t {
            '-' | '–' | '—' | '−' => matches!(c, '-' | '–' | '—' | '−'),
            _ => c == t,
        };
        if !same {
            return None;
        }
        at += c.len_utf8();
        if matches!(t, '[' | '(' | '{') {
            at = skip_space(at);
        }
    }
    Some(at)
}

fn token_tail_start(text: &str, token: &str) -> Option<usize> {
    text.char_indices()
        .map(|(at, _)| at)
        .find(|&at| token_match_len(&text[at..], token) == Some(text.len() - at))
}

fn trim_within(text: &str, range: Range<usize>) -> Range<usize> {
    let slice = &text[range.clone()];
    let start = range.start + (slice.len() - slice.trim_start().len());
    let end = range.start + slice.trim_end().len();
    start..end.max(start)
}

pub struct Tag {
    pub range: Range<usize>,
    pub names: Vec<String>,
    pub content: Range<usize>,
}

pub fn scan_tag(s: &str, at: usize) -> Option<Tag> {
    let bytes = s.as_bytes();
    let mut j = at + 1;
    let mut names = Vec::new();
    loop {
        if !bytes.get(j).is_some_and(|&b| is_ident_start(b)) {
            return None;
        }
        let k = j + bytes[j..].iter().take_while(|&&b| is_ident_byte(b)).count();
        names.push(s[j..k].to_string());
        let mut k = k + bytes[k..].iter().take_while(|&&b| b == b' ').count();
        if bytes.get(k) != Some(&b'+') {
            j = k;
            break;
        }
        k += 1;
        j = k + bytes[k..].iter().take_while(|&&b| b == b' ').count();
    }
    if bytes.get(j) != Some(&b'{') {
        return None;
    }
    let mut depth = 0;
    let mut k = j;
    while k < bytes.len() {
        match bytes[k] {
            b'\\' => k += 1,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return (bytes.get(k + 1) == Some(&b'\\'))
                        .then(|| Tag { range: at..k + 2, names, content: j + 1..k });
                }
            }
            _ => {}
        }
        k += 1;
    }
    None
}

pub fn skip_span(s: &str, at: usize) -> usize {
    let bytes = s.as_bytes();
    if bytes[at] == b'`' {
        let ticks = bytes[at..].iter().take_while(|&&b| b == b'`').count();
        let fence = &s[at..at + ticks];
        return match s[at + ticks..].find(fence) {
            Some(k) => at + ticks + k + ticks,
            None => at + ticks,
        };
    }
    if bytes[at] == b'$' && let Some(k) = s[at + 1..].find('$') {
        return at + 1 + k + 1;
    }
    at + 1
}

pub fn block_tag(line: &str) -> Option<Vec<String>> {
    let inner = line.trim().strip_prefix('\\')?.strip_suffix('\\')?;
    let names: Vec<String> = inner.split('+').map(|n| n.trim().to_string()).collect();
    let valid = |n: &String| n.bytes().next().is_some_and(is_ident_start) && n.bytes().all(is_ident_byte);
    names.iter().all(valid).then_some(names)
}

impl Styles {
    pub fn read(&mut self, body: &str) {
        let mut p = Parser { s: body, i: 0 };
        loop {
            p.ws();
            if p.i >= body.len() {
                return;
            }
            let at = p.i;
            let read = match p.ident().as_deref() {
                Some("style") => p.ident().zip(p.brace_body()).map(|(name, css)| {
                    self.looks.insert(name, Look::from_css(css));
                }),
                Some("rule") => p.ident().zip(p.rule_arms()).map(|(name, arms)| {
                    self.rules.insert(name, arms);
                }),
                Some("table") => {
                    let name = p.ident().or_else(|| p.lit("*").then(|| "*".to_string()));
                    name.zip(p.table_arms()).map(|(name, arms)| {
                        self.tables.insert(name, arms);
                    })
                }
                _ => None,
            };
            if read.is_none() {
                p.i = at;
                p.skip_item();
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.looks.is_empty()
    }

    fn is_style(&self, name: &str) -> bool {
        self.looks.contains_key(name)
    }

    fn usable(&self, names: &[String]) -> bool {
        names.iter().all(|n| self.is_style(n) || self.rules.contains_key(n))
    }

    pub fn all_styles(&self, names: &[String]) -> bool {
        names.iter().all(|n| self.is_style(n))
    }

    pub fn binding(&self, names: &[String]) -> Option<&[TableArm]> {
        match names {
            [only] => self.tables.get(only).map(Vec::as_slice),
            _ => None,
        }
    }

    pub fn look(&self, names: &[String]) -> Option<Look> {
        if names.is_empty() {
            return None;
        }
        let mut seen: Vec<&String> = Vec::new();
        for n in names {
            if !seen.contains(&n) {
                seen.push(n);
            }
        }
        let look = seen.iter().fold(Look::default(), |acc, n| acc.over(self.looks[n.as_str()]));
        Some(look.with_contrast())
    }

    fn eval_rule(&self, name: &str, text: &str, content: Range<usize>) -> Option<(Vec<String>, Range<usize>)> {
        let trimmed = trim_within(text, content.clone());
        let t = &text[trimmed.clone()];
        for arm in &self.rules[name] {
            for pattern in &arm.patterns {
                let kept = match pattern {
                    Pattern::Any => content.clone(),
                    Pattern::Token(token) => match token_match_len(t, token) {
                        Some(len) => trim_within(text, trimmed.start + len..trimmed.end),
                        None => match token_tail_start(t, token) {
                            Some(at) => trim_within(text, trimmed.start..trimmed.start + at),
                            None => continue,
                        },
                    },
                    Pattern::Span { lo, hi, hi_inclusive } => match first_number(t) {
                        Some((v, unit)) if in_span(lo, hi, *hi_inclusive, v, &unit) => content.clone(),
                        _ => continue,
                    },
                };
                let names = arm.target.iter().filter(|n| self.is_style(n)).cloned().collect();
                return Some((names, kept));
            }
        }
        None
    }

    fn resolve(&self, target: &[String], text: &str, content: Range<usize>) -> (Vec<String>, Range<usize>) {
        let mut names = Vec::new();
        let mut kept = content;
        for n in target {
            if self.is_style(n) {
                names.push(n.clone());
            } else if self.rules.contains_key(n) && let Some((got, out)) = self.eval_rule(n, text, kept.clone()) {
                names.extend(got);
                kept = out;
            }
        }
        (names, kept)
    }

    pub fn tags(&self, s: &str, within: Range<usize>) -> Vec<Tag> {
        let mut out = Vec::new();
        let bytes = s.as_bytes();
        let mut i = within.start;
        while i < within.end {
            match bytes[i] {
                b'`' | b'$' => i = skip_span(s, i),
                b'\\' => match scan_tag(&s[..within.end], i) {
                    Some(tag) if self.usable(&tag.names) => {
                        i = tag.range.end;
                        out.push(tag);
                    }
                    _ => i += 2,
                },
                _ => i += 1,
            }
        }
        out
    }

    fn tag_marks(&self, s: &str, tag: &Tag, out: &mut Vec<Mark>) -> (Vec<String>, Range<usize>) {
        out.push(Mark::Hide(tag.range.start..tag.content.start));
        out.push(Mark::Hide(tag.content.end..tag.range.end));
        let (names, kept) = self.resolve(&tag.names, s, tag.content.clone());
        if kept.start > tag.content.start {
            out.push(Mark::Hide(tag.content.start..kept.start));
        }
        if kept.end < tag.content.end {
            out.push(Mark::Hide(kept.end..tag.content.end));
        }
        out.extend(self.inline_marks(s, kept.clone()));
        (names, kept)
    }

    pub fn inline_marks(&self, s: &str, within: Range<usize>) -> Vec<Mark> {
        let mut out = Vec::new();
        for tag in self.tags(s, within) {
            let at = out.len();
            let (names, kept) = self.tag_marks(s, &tag, &mut out);
            if let Some(look) = self.look(&names) {
                out.insert(at, Mark::Paint { range: kept, look });
            }
        }
        out
    }

    pub fn cell_marks(&self, s: &str, cell: Range<usize>) -> Option<(Vec<String>, Vec<Mark>)> {
        let tags = self.tags(s, cell);
        if tags.is_empty() {
            return None;
        }
        let mut names = Vec::new();
        let mut marks = Vec::new();
        for tag in &tags {
            names.extend(self.tag_marks(s, tag, &mut marks).0);
        }
        Some((names, marks))
    }

    pub fn plain(&self, s: &str, cell: Range<usize>) -> String {
        let text = match self.tags(s, cell.clone()).first() {
            Some(tag) => format!("{}{}{}", &s[cell.start..tag.range.start], &s[tag.content.clone()], &s[tag.range.end..cell.end]),
            None => s[cell].to_string(),
        };
        text.replace(['*', '_', '`'], "").trim().to_string()
    }

    pub fn star_arms(&self) -> &[TableArm] {
        self.tables.get("*").map(Vec::as_slice).unwrap_or_default()
    }

    pub fn cell_look(&self, cell: &CellSite<'_>, s: &str, range: Range<usize>, bound: &[TableArm]) -> (Vec<String>, Range<usize>) {
        let mut hits: Vec<(usize, usize, &TableArm)> = Vec::new();
        let star = self.star_arms();
        let arms = star.iter().map(|a| (0, a)).chain(bound.iter().map(|a| (10, a)));
        for (order, (bonus, arm)) in arms.enumerate() {
            let col_match = |key: &Key| match key {
                Key::Index(i) => *i == cell.col,
                Key::Name(n) => cell.col_of.get(&n.to_lowercase()) == Some(&cell.col),
            };
            let row_match = |key: &Key| match key {
                Key::Index(i) => cell.row >= 1 && *i == cell.row,
                Key::Name(n) => n.to_lowercase() == cell.first.to_lowercase(),
            };
            let body = cell.row >= 1;
            let (hit, spec) = match &arm.selector {
                Selector::Header => (!body, 1),
                Selector::Body => (body, 1),
                Selector::Col(key) => (body && col_match(key), 2),
                Selector::Row(key) => (body && row_match(key), 2),
                Selector::Cell(row, col) => (body && row_match(row) && col_match(col), 3),
            };
            if hit {
                hits.push((spec + bonus, order, arm));
            }
        }
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        for (_, _, arm) in hits {
            let (names, kept) = self.resolve(&arm.target, s, range.clone());
            if !names.is_empty() {
                return (names, kept);
            }
        }
        (Vec::new(), range)
    }
}

pub struct CellSite<'a> {
    pub row: usize,
    pub col: usize,
    pub first: String,
    pub col_of: &'a HashMap<String, usize>,
}
