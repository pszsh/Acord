/// formats a scalar+unit pair in SPICE notation.
pub(crate) fn format_spice(n: f64, unit: &str) -> String {
    if n == 0.0 {
        return format!("0{}", unit);
    }
    if !n.is_finite() {
        return format!("{}{}", n, unit);
    }
    let abs_n = n.abs();
    let (prefix, scale): (&str, f64) = if abs_n >= 1e18 {
        ("E", 1e18)
    } else if abs_n >= 1e15 {
        ("P", 1e15)
    } else if abs_n >= 1e12 {
        ("T", 1e12)
    } else if abs_n >= 1e9 {
        ("G", 1e9)
    } else if abs_n >= 1e6 {
        ("M", 1e6)
    } else if abs_n >= 1e3 {
        ("k", 1e3)
    } else if abs_n >= 1.0 {
        ("", 1.0)
    } else if abs_n >= 1e-3 {
        ("m", 1e-3)
    } else if abs_n >= 1e-6 {
        ("µ", 1e-6)
    } else if abs_n >= 1e-9 {
        ("n", 1e-9)
    } else if abs_n >= 1e-12 {
        ("p", 1e-12)
    } else if abs_n >= 1e-15 {
        ("f", 1e-15)
    } else {
        ("a", 1e-18)
    };
    let mantissa = n / scale;
    let mag = mantissa.abs().log10().floor() as i32;
    let decimals = (2 - mag).max(0) as usize;
    let raw = format!("{:.*}", decimals, mantissa);
    let trimmed: &str = if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.')
    } else {
        raw.as_str()
    };
    format!("{}{}{}{}", trimmed, prefix, unit_separator(unit), unit)
}

pub(crate) fn unit_separator(unit: &str) -> &'static str {
    let compound = unit.chars().any(|c| !c.is_ascii_alphabetic());
    if compound && !unit.is_empty() { " " } else { "" }
}
