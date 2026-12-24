/// one `/=` line's value, with the line of the source it was written on, counted from 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub line: usize,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panicked {
    pub line: Option<usize>,
    pub message: String,
}

const OPEN: char = '\u{1}';
const VALUE: char = '\u{2}';
const CLOSE: char = '\u{3}';

/// splits a program's output into its `/=` values and whatever else it printed.
pub fn framed(output: &str) -> (Vec<Shown>, String) {
    let mut shown = Vec::new();
    let mut printed = String::new();
    let mut rest = output;
    while let Some(open) = rest.find(OPEN) {
        printed.push_str(&rest[..open]);
        let after = &rest[open + OPEN.len_utf8()..];
        let Some((line, value)) = after.split_once(VALUE) else {
            printed.push_str(after);
            return (shown, printed);
        };
        let Some((text, tail)) = value.split_once(CLOSE) else {
            printed.push_str(value);
            return (shown, printed);
        };
        match line.parse() {
            Ok(line) => shown.push(Shown { line, text: text.to_string() }),
            Err(_) => printed.push_str(text),
        }
        rest = tail.strip_prefix('\n').unwrap_or(tail);
    }
    printed.push_str(rest);
    (shown, printed)
}

/// the panic a program's standard error reports, with its line when it panicked in `source`.
pub fn panicked(stderr: &str, source: &str) -> Panicked {
    let lead = format!("panicked at {source}:");
    let Some(at) = stderr.find(&lead) else {
        return Panicked { line: None, message: stderr.trim().to_string() };
    };
    let place = &stderr[at + lead.len()..];
    let line = place.split(':').next().and_then(|line| line.parse().ok());
    let message = place.split_once('\n').map(|(_, message)| message).unwrap_or("");
    let message = message.lines().take_while(|line| !line.starts_with("note: ")).collect::<Vec<_>>().join("\n");
    Panicked { line, message: message.trim().to_string() }
}
