use alacritty_terminal::term::TermMode;
use iced_wgpu::core::keyboard::key::Named;
use iced_wgpu::core::keyboard::{Key, Modifiers};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    Bytes(Vec<u8>),
    Copy,
    Paste,
    Nothing,
}

fn shortcut(key: &Key, modifiers: Modifiers) -> Option<Typed> {
    let Key::Character(c) = key else { return None };
    let command = match cfg!(target_os = "macos") {
        true => modifiers.logo() && !modifiers.control(),
        false => modifiers.control() && modifiers.shift(),
    };
    match (command, c.to_ascii_lowercase().as_str()) {
        (true, "c") => Some(Typed::Copy),
        (true, "v") => Some(Typed::Paste),
        (true, _) => Some(Typed::Nothing),
        (false, _) => None,
    }
}

fn modifier_code(modifiers: Modifiers) -> u8 {
    1 + u8::from(modifiers.shift()) + 2 * u8::from(modifiers.alt()) + 4 * u8::from(modifiers.control())
}

fn cursor_key(letter: char, modifiers: Modifiers, mode: TermMode) -> Vec<u8> {
    match (modifier_code(modifiers), mode.contains(TermMode::APP_CURSOR)) {
        (1, true) => format!("\x1bO{letter}").into_bytes(),
        (1, false) => format!("\x1b[{letter}").into_bytes(),
        (code, _) => format!("\x1b[1;{code}{letter}").into_bytes(),
    }
}

fn tilde_key(number: u8, modifiers: Modifiers) -> Vec<u8> {
    match modifier_code(modifiers) {
        1 => format!("\x1b[{number}~").into_bytes(),
        code => format!("\x1b[{number};{code}~").into_bytes(),
    }
}

fn meta(bytes: Vec<u8>, modifiers: Modifiers) -> Vec<u8> {
    match modifiers.alt() {
        true => [b"\x1b".as_slice(), &bytes].concat(),
        false => bytes,
    }
}

fn named(key: Named, modifiers: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let bytes = match key {
        Named::Enter => meta(b"\r".to_vec(), modifiers),
        Named::Backspace => meta(vec![0x7f], modifiers),
        Named::Tab if modifiers.shift() => b"\x1b[Z".to_vec(),
        Named::Tab => b"\t".to_vec(),
        Named::Escape => b"\x1b".to_vec(),
        Named::Space if modifiers.control() => vec![0],
        Named::Space => meta(b" ".to_vec(), modifiers),
        Named::ArrowUp => cursor_key('A', modifiers, mode),
        Named::ArrowDown => cursor_key('B', modifiers, mode),
        Named::ArrowRight => cursor_key('C', modifiers, mode),
        Named::ArrowLeft => cursor_key('D', modifiers, mode),
        Named::Home => cursor_key('H', modifiers, mode),
        Named::End => cursor_key('F', modifiers, mode),
        Named::Insert => tilde_key(2, modifiers),
        Named::Delete => tilde_key(3, modifiers),
        Named::PageUp => tilde_key(5, modifiers),
        Named::PageDown => tilde_key(6, modifiers),
        Named::F1 => b"\x1bOP".to_vec(),
        Named::F2 => b"\x1bOQ".to_vec(),
        Named::F3 => b"\x1bOR".to_vec(),
        Named::F4 => b"\x1bOS".to_vec(),
        Named::F5 => tilde_key(15, modifiers),
        Named::F6 => tilde_key(17, modifiers),
        Named::F7 => tilde_key(18, modifiers),
        Named::F8 => tilde_key(19, modifiers),
        Named::F9 => tilde_key(20, modifiers),
        Named::F10 => tilde_key(21, modifiers),
        Named::F11 => tilde_key(23, modifiers),
        Named::F12 => tilde_key(24, modifiers),
        _ => return None,
    };
    Some(bytes)
}

fn control(c: char) -> Option<u8> {
    match c.to_ascii_lowercase() {
        letter @ 'a'..='z' => Some(letter as u8 - b'a' + 1),
        '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '8' | '?' => Some(0x7f),
        _ => None,
    }
}

pub fn typed(key: &Key, modified: &Key, text: Option<&str>, modifiers: Modifiers, mode: TermMode) -> Typed {
    if let Some(shortcut) = shortcut(key, modifiers) {
        return shortcut;
    }
    if let Key::Named(name) = key {
        return named(*name, modifiers, mode).map_or(Typed::Nothing, Typed::Bytes);
    }
    let Key::Character(unmodified) = key else { return Typed::Nothing };
    let first = unmodified.chars().next();
    if modifiers.control() {
        return first.and_then(control).map_or(Typed::Nothing, |byte| Typed::Bytes(meta(vec![byte], modifiers)));
    }
    if modifiers.alt() {
        let base = match modifiers.shift() {
            true => unmodified.to_uppercase(),
            false => unmodified.to_string(),
        };
        return Typed::Bytes(meta(base.into_bytes(), modifiers));
    }
    let produced = match (text, modified) {
        (Some(text), _) => text.to_string(),
        (None, Key::Character(c)) => c.to_string(),
        (None, _) => return Typed::Nothing,
    };
    Typed::Bytes(produced.into_bytes())
}

pub fn pasted(text: &str, bracketed: bool) -> Vec<u8> {
    let clean = text.replace("\r\n", "\r").replace('\n', "\r");
    match bracketed {
        true => [b"\x1b[200~".as_slice(), clean.replace('\x1b', "").as_bytes(), b"\x1b[201~"].concat(),
        false => clean.into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn character(c: &str) -> Key {
        Key::Character(c.into())
    }

    fn bytes(b: &[u8]) -> Typed {
        Typed::Bytes(b.to_vec())
    }

    #[test]
    fn an_arrow_sends_the_application_form_only_when_the_program_asks_for_it() {
        let up = |mode| typed(&Key::Named(Named::ArrowUp), &Key::Named(Named::ArrowUp), None, Modifiers::empty(), mode);
        is((up(TermMode::empty()), up(TermMode::APP_CURSOR)), (bytes(b"\x1b[A"), bytes(b"\x1bOA")), "Up, normally, then in application cursor mode")
            .expect("a full-screen program that turns on application cursor keys gets ESC O, and a shell prompt gets ESC [");
    }

    #[test]
    fn control_with_a_letter_sends_its_control_byte_and_option_puts_escape_before_the_plain_key() {
        let ctrl_c = typed(&character("c"), &character("c"), None, Modifiers::CTRL, TermMode::empty());
        let option_b = typed(&character("b"), &character("∫"), Some("∫"), Modifiers::ALT, TermMode::empty());
        let plain_b = typed(&character("b"), &character("b"), Some("b"), Modifiers::empty(), TermMode::empty());
        is((ctrl_c, option_b, plain_b), (bytes(&[3]), bytes(b"\x1bb"), bytes(b"b")), "Control-C, Option-B, then B")
            .expect("Control-C is byte 3, Option is Meta and sends ESC then b rather than the composed ∫, and a plain key sends its text");
    }

    #[test]
    fn a_paste_is_bracketed_only_when_the_program_asked_for_bracketed_paste() {
        is(
            (pasted("a\nb", true), pasted("a\nb", false)),
            (b"\x1b[200~a\rb\x1b[201~".to_vec(), b"a\rb".to_vec()),
            "a two-line paste into a bracketing program, then into one that does not bracket",
        )
        .expect("newlines become returns, and the paste is wrapped in 200~ and 201~ only when the program turned bracketed paste on");
    }
}
