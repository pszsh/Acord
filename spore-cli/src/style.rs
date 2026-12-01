use std::io::IsTerminal;

pub fn wants_colour() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    match std::env::var("CLICOLOR_FORCE") {
        Ok(value) if !value.is_empty() && value != "0" => return true,
        _ => {}
    }
    match std::env::var("TERM") {
        Err(_) => false,
        Ok(term) => term != "dumb" && std::io::stderr().is_terminal(),
    }
}

pub fn duration(secs: f64) -> String {
    let millis = (secs * 1000.0).max(0.0) as u64;
    match millis < 1000 {
        true => format!("{millis}ms"),
        false => format!("{:.2}s", secs),
    }
}

#[derive(Clone, Copy)]
pub struct Style {
    on: bool,
}

impl Style {
    pub fn new(on: bool) -> Style {
        Style { on }
    }

    pub fn on(&self) -> bool {
        self.on
    }

    pub fn italic(&self, text: &str) -> String {
        self.paint("3", text)
    }

    pub fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }

    pub fn bold_italic(&self, text: &str) -> String {
        self.paint("1;3", text)
    }

    pub fn line(&self, word: &str, rest: &str) -> String {
        format!("{} {rest}", self.label(word))
    }

    pub fn compiling(&self, name: &str, version: &str) -> String {
        format!("{} {} {}", self.paint("2", &format!("{:>12}", "Compiling")), self.paint("1", name), self.paint("2", &format!("v{version}")))
    }

    pub fn progress(&self, done: usize, total: usize, names: &[&str], width: usize) -> String {
        let rest = names.join(", ");
        let budget = width.saturating_sub(12 + 1 + 20 + 1 + format!("{done}/{total}").len() + 2);
        let shown: String = match rest.chars().count() <= budget {
            true => rest,
            false => format!("{}…", rest.chars().take(budget.saturating_sub(1)).collect::<String>()),
        };
        format!("{} {} {done}/{total} {shown}", self.label("Building"), self.bar(done, total))
    }

    pub fn finished(&self, profile: &str, secs: f64) -> String {
        format!("{} {} `{profile}` profile in {}", self.paint("32", "✓"), self.paint("2", "Finished"), duration(secs))
    }

    pub fn fresh(&self, profile: &str, secs: f64) -> String {
        format!("{} {} `{profile}` profile in {}", self.paint("32", "✓"), self.paint("2", "Fresh"), duration(secs))
    }

    fn label(&self, word: &str) -> String {
        self.paint("2", &format!("{word:>12}"))
    }

    fn paint(&self, codes: &str, text: &str) -> String {
        match self.on {
            true => format!("\x1b[{codes}m{text}\x1b[0m"),
            false => text.to_string(),
        }
    }

    fn bar(&self, done: usize, total: usize) -> String {
        let filled = done * 20 / total.max(1);
        let rest = 20 - filled;
        format!("{}{}", self.paint("36", &"━".repeat(filled)), self.paint("2", &"━".repeat(rest)))
    }
}

#[cfg(test)]
mod checks {
    use super::*;

    fn plain() -> Style {
        Style::new(false)
    }

    fn coloured() -> Style {
        Style::new(true)
    }

    #[test]
    fn a_duration_under_a_second_is_milliseconds() {
        assert_eq!(duration(0.42), "420ms");
        assert_eq!(duration(0.0), "0ms");
    }

    #[test]
    fn a_duration_over_a_second_is_seconds() {
        assert_eq!(duration(4.21), "4.21s");
        assert_eq!(duration(1.0), "1.00s");
    }

    #[test]
    fn plain_lines_have_no_escapes() {
        let line = plain().compiling("acord-core", "0.1.0");
        assert_eq!(line, "   Compiling acord-core v0.1.0");
        assert!(!line.contains('\x1b'));
    }

    #[test]
    fn the_compiling_label_is_dimmed_only_when_coloured() {
        let plain_line = plain().compiling("acord-core", "0.1.0");
        let coloured_line = coloured().compiling("acord-core", "0.1.0");
        assert!(!plain_line.contains('\x1b'));
        assert!(coloured_line.contains("\x1b[2m"));
        assert!(coloured_line.contains("\x1b[1macord-core\x1b[0m"));
    }

    #[test]
    fn coloured_lines_carry_escapes() {
        let line = coloured().compiling("acord-core", "0.1.0");
        assert!(line.contains("\x1b["));
        assert!(line.contains("acord-core"));
    }

    #[test]
    fn the_progress_line_names_the_count_and_a_bar() {
        let line = plain().progress(12, 85, &["cranelift-codegen", "object"], 80);
        assert!(line.contains("12/85"));
        assert!(line.contains("━"));
        assert!(line.contains("cranelift-codegen"));
    }

    #[test]
    fn the_finished_line_ticks_and_times() {
        assert_eq!(plain().finished("spore", 4.21), "✓ Finished `spore` profile in 4.21s");
    }

    #[test]
    fn the_fresh_line_says_fresh() {
        assert_eq!(plain().fresh("spore", 0.42), "✓ Fresh `spore` profile in 420ms");
    }
}
