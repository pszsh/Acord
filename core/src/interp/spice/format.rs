use crate::interp::value::format_number;

const PREFIXES: &[(&str, f64)] = &[
    ("Q", 1e30),
    ("ronna", 1e27),
    ("Y", 1e24),
    ("Z", 1e21),
    ("E", 1e18),
    ("P", 1e15),
    ("T", 1e12),
    ("G", 1e9),
    ("M", 1e6),
    ("k", 1e3),
    ("", 1.0),
    ("m", 1e-3),
    ("µ", 1e-6),
    ("n", 1e-9),
    ("p", 1e-12),
    ("f", 1e-15),
    ("a", 1e-18),
    ("z", 1e-21),
    ("y", 1e-24),
    ("r", 1e-27),
    ("q", 1e-30),
];

/// formats a scalar+unit pair in SPICE notation.
pub(crate) fn format_spice(n: f64, unit: &str) -> String {
    if n == 0.0 {
        return format!("0{}", shown_unit(unit));
    }
    if !n.is_finite() {
        return format!("{}{}", n, shown_unit(unit));
    }
    let abs_n = n.abs();
    let &(prefix, scale) = PREFIXES.iter().find(|(_, scale)| abs_n >= *scale).unwrap_or(&PREFIXES[PREFIXES.len() - 1]);
    let unit = shown_unit(unit);
    format!("{}{}{}{}", format_number(n / scale), prefix, unit_separator(&unit), unit)
}

pub(crate) fn unit_separator(unit: &str) -> &'static str {
    let compound = unit.chars().any(|c| !c.is_alphabetic());
    if compound && !unit.is_empty() { " " } else { "" }
}

pub(crate) fn shown_unit(unit: &str) -> String {
    let mut out = String::with_capacity(unit.len());
    let mut word = String::new();
    for c in unit.chars().chain(std::iter::once('\0')) {
        if c.is_alphabetic() {
            word.push(c);
            continue;
        }
        out.push_str(if word == "ohm" { "Ω" } else { &word });
        word.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}
