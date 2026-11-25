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

fn finds(query: &str, text: &str, wanted: &[&str]) -> Result<(), String> {
    let pattern = Pattern::written(query, Flags::default())?;
    let got: Vec<&str> = pattern.found(text).into_iter().map(|range| &text[range]).collect();
    match got == wanted {
        true => Ok(()),
        false => Err(format!("{query} in {text:?} found {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(editor::pattern::Pattern::written)]
fn classes_ranges_and_nested_classes_find_every_character_they_name() -> Result<(), String> {
    finds("[a-z]", "ab123cd", &["a", "b", "c", "d"])?;
    finds("[1-9]", "ab123cd", &["1", "2", "3"])?;
    finds("[a|b]", "a|bc", &["a", "|", "b"])?;
    finds("/[[abc][def]]/g", "ab123cd", &["a", "b", "c", "d"])
}

#[sapling::breaks(classes_ranges_and_nested_classes_find_every_character_they_name)]
fn a_range_finds_nothing_outside_it() -> Result<(), String> {
    finds("[a-c]", "ab123cd", &["a", "b", "c", "d"])
}

#[sapling::seed(classes_ranges_and_nested_classes_find_every_character_they_name)]
fn a_caret_starts_every_line_by_default_and_only_the_text_without_m() -> Result<(), String> {
    finds("^\\w", "ab\ncd", &["a", "c"])?;
    finds("/^\\w/g", "ab\ncd", &["a"])
}

#[sapling::breaks(a_caret_starts_every_line_by_default_and_only_the_text_without_m)]
fn without_m_a_caret_never_reaches_the_second_line() -> Result<(), String> {
    finds("/^\\w/g", "ab\ncd", &["a", "c"])
}

#[sapling::seed(classes_ranges_and_nested_classes_find_every_character_they_name)]
fn written_flags_choose_case_and_how_many_matches() -> Result<(), String> {
    finds("/b/gi", "abAB", &["b", "B"])?;
    finds("/b/i", "abAB", &["b"])
}

#[sapling::breaks(written_flags_choose_case_and_how_many_matches)]
fn without_i_case_still_counts() -> Result<(), String> {
    finds("/b/g", "abAB", &["b", "B"])
}

fn replaced(query: &str, text: &str, template: &str) -> Result<String, String> {
    let pattern = Pattern::written(query, Flags::default())?;
    let mut out = String::new();
    let mut from = 0;
    for range in pattern.found(text) {
        out.push_str(&text[from..range.start]);
        out.push_str(&pattern.replacement(text, range.start, template));
        from = range.end;
    }
    out.push_str(&text[from..]);
    Ok(out)
}

fn replaces(query: &str, text: &str, template: &str, wanted: &str) -> Result<(), String> {
    let got = replaced(query, text, template)?;
    match got == wanted {
        true => Ok(()),
        false => Err(format!("replacing {query} with {template:?} in {text:?} gave {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(classes_ranges_and_nested_classes_find_every_character_they_name)]
fn a_replacement_reads_its_groups_where_the_match_stands_in_the_text() -> Result<(), String> {
    replaces("^(é)(\\w)", "éx\néy", "$2$1", "xé\nyé")
}

#[sapling::breaks(a_replacement_reads_its_groups_where_the_match_stands_in_the_text)]
fn a_group_that_is_not_there_puts_nothing() -> Result<(), String> {
    replaces("^(é)(\\w)", "éx\néy", "$3$1", "xé\nyé")
}

fn searches(after_slash: &str, text: &str, wanted: &[&str]) -> Result<(), String> {
    let got: Vec<&str> = Pattern::searched(after_slash)?.found(text).into_iter().map(|range| &text[range]).collect();
    match got == wanted {
        true => Ok(()),
        false => Err(format!("/{after_slash} in {text:?} found {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(classes_ranges_and_nested_classes_find_every_character_they_name)]
fn a_vim_search_reads_flags_after_its_closing_slash_and_keeps_gm_without_one() -> Result<(), String> {
    searches("b/gi", "abAB", &["b", "B"])?;
    searches("^b", "b\nb", &["b", "b"])
}

#[sapling::breaks(a_vim_search_reads_flags_after_its_closing_slash_and_keeps_gm_without_one)]
fn a_search_without_i_keeps_case() -> Result<(), String> {
    searches("b/g", "abAB", &["b", "B"])
}
