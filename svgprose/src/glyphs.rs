use unicode_normalization::UnicodeNormalization;

pub(crate) fn combining_mark(c: char) -> Option<char> {
    Some(match c {
        '\u{00B4}' | '\'' => '\u{0301}',
        '\u{02C7}' => '\u{030C}',
        '`' | '\u{02CB}' => '\u{0300}',
        '^' | '\u{02C6}' => '\u{0302}',
        '\u{00A8}' => '\u{0308}',
        '~' | '\u{02DC}' => '\u{0303}',
        '\u{02D9}' => '\u{0307}',
        '\u{02DA}' => '\u{030A}',
        '\u{00AF}' | '\u{02C9}' => '\u{0304}',
        '\u{02D8}' => '\u{0306}',
        '\u{00B8}' => '\u{0327}',
        _ => return None,
    })
}

pub(crate) fn is_lone_accent(text: &str) -> Option<char> {
    let mut chars = text.chars().filter(|c| !c.is_whitespace());
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    combining_mark(first)
}

fn dotted(c: char) -> Option<char> {
    match c {
        '\u{0131}' => Some('i'),
        '\u{0237}' => Some('j'),
        _ => None,
    }
}

fn is_mark(c: char) -> bool {
    ('\u{0300}'..='\u{036F}').contains(&c)
}

pub(crate) fn normalise(text: &str) -> String {
    let mut settled = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match combining_mark(c) {
            Some(mark) if chars.peek().is_some_and(|n| n.is_alphabetic()) => {
                settled.push(chars.next().unwrap_or(c));
                settled.push(mark);
            }
            _ => settled.push(c),
        }
    }

    let mut out = String::with_capacity(settled.len());
    let mut settled = settled.chars().peekable();
    while let Some(c) = settled.next() {
        match dotted(c) {
            Some(plain) if settled.peek().copied().is_some_and(is_mark) => out.push(plain),
            _ => out.push(c),
        }
    }
    out.nfkc().nfc().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_accent_before_a_letter_lands_on_it() {
        assert_eq!(normalise("Gonz\u{00B4}alez"), "González");
        assert_eq!(normalise("V\u{00B4}yborn\u{00B4}y"), "Výborný");
    }

    #[test]
    fn ligatures_fold_to_their_letters() {
        assert_eq!(normalise("di\u{FB00}erent"), "different");
        assert_eq!(normalise("\u{FB01}eld"), "field");
    }

    #[test]
    fn a_dotless_letter_under_an_accent_gets_its_dot_back() {
        assert_eq!(normalise("Garc\u{00B4}\u{0131}a"), "Garc\u{ED}a");
        assert_eq!(normalise("\u{0131}sland"), "\u{0131}sland");
    }

    #[test]
    fn ordinary_text_is_untouched() {
        assert_eq!(normalise("plain ascii, 42."), "plain ascii, 42.");
    }

    #[test]
    fn a_lone_accent_run_is_recognised() {
        assert_eq!(is_lone_accent(" \u{02C7} "), Some('\u{030C}'));
        assert_eq!(is_lone_accent("ab"), None);
        assert_eq!(is_lone_accent("x"), None);
    }
}
