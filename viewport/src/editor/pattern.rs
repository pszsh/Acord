use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags {
    pub global: bool,
    pub insensitive: bool,
    pub multi_line: bool,
    pub dot_all: bool,
    pub extended: bool,
    pub lazy: bool,
}

impl Default for Flags {
    fn default() -> Flags {
        Flags { global: true, insensitive: false, multi_line: true, dot_all: false, extended: false, lazy: false }
    }
}

pub const FLAG_LETTERS: [char; 6] = ['g', 'i', 'm', 's', 'x', 'U'];

impl Flags {
    pub const NONE: Flags = Flags { global: false, insensitive: false, multi_line: false, dot_all: false, extended: false, lazy: false };

    pub fn parse(letters: &str) -> Result<Flags, String> {
        letters.chars().try_fold(Flags::NONE, |flags, letter| flags.with(letter, true).ok_or(format!("{letter} is not a flag; the flags are g, i, m, s, x and U")))
    }

    pub fn has(self, letter: char) -> bool {
        match letter {
            'g' => self.global,
            'i' => self.insensitive,
            'm' => self.multi_line,
            's' => self.dot_all,
            'x' => self.extended,
            'U' => self.lazy,
            _ => false,
        }
    }

    pub fn with(mut self, letter: char, on: bool) -> Option<Flags> {
        let flag = match letter {
            'g' => &mut self.global,
            'i' => &mut self.insensitive,
            'm' => &mut self.multi_line,
            's' => &mut self.dot_all,
            'x' => &mut self.extended,
            'U' => &mut self.lazy,
            _ => return None,
        };
        *flag = on;
        Some(self)
    }

    pub fn toggled(self, letter: char) -> Flags {
        self.with(letter, !self.has(letter)).unwrap_or(self)
    }

    pub fn letters(self) -> String {
        FLAG_LETTERS.iter().filter(|&&letter| self.has(letter)).collect()
    }
}

#[derive(Debug, Clone)]
pub struct Pattern {
    regex: regex::Regex,
    global: bool,
}

fn slashed(query: &str) -> Option<(&str, &str)> {
    let inner = query.strip_prefix('/')?;
    let close = inner.rfind('/')?;
    let (pattern, flags) = (&inner[..close], &inner[close + 1..]);
    flags.chars().all(|c| FLAG_LETTERS.contains(&c)).then_some((pattern, flags))
}

impl Pattern {
    pub fn new(source: &str, flags: Flags) -> Result<Pattern, String> {
        let regex = regex::RegexBuilder::new(source)
            .case_insensitive(flags.insensitive)
            .multi_line(flags.multi_line)
            .dot_matches_new_line(flags.dot_all)
            .ignore_whitespace(flags.extended)
            .swap_greed(flags.lazy)
            .build()
            .map_err(|why| why.to_string())?;
        Ok(Pattern { regex, global: flags.global })
    }

    pub fn written(query: &str, flags: Flags) -> Result<Pattern, String> {
        match slashed(query) {
            Some((source, letters)) => Pattern::new(source, Flags::parse(letters)?),
            None => Pattern::new(query, flags),
        }
    }

    pub fn searched(after_slash: &str) -> Result<Pattern, String> {
        match slashed(&format!("/{after_slash}")) {
            Some((source, letters)) => Pattern::new(source, Flags::parse(letters)?),
            None => Pattern::new(after_slash, Flags::default()),
        }
    }

    pub fn found(&self, text: &str) -> Vec<Range<usize>> {
        let all = self.regex.find_iter(text).map(|m| m.range());
        match self.global {
            true => all.collect(),
            false => all.take(1).collect(),
        }
    }

    pub fn replacement(&self, text: &str, at: usize, template: &str) -> String {
        let mut out = String::new();
        if let Some(captures) = self.regex.captures_at(text, at) {
            captures.expand(template, &mut out);
        }
        out
    }
}
