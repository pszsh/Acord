pub(crate) const SPICE_UNITS: &[&str] = &["F", "H", "Hz", "V", "A", "W", "R", "ohm", "Ω", "S", "J"];

const RONNA: &str = "ronna";

pub(crate) fn spice_prefix_scale(c: char) -> Option<f64> {
    match c {
        'Q' => Some(1e30),
        'Y' => Some(1e24),
        'Z' => Some(1e21),
        'E' => Some(1e18),
        'P' => Some(1e15),
        't' | 'T' => Some(1e12),
        'G' | 'b' | 'B' => Some(1e9),
        'M' => Some(1e6),
        'k' | 'K' => Some(1e3),
        'm' => Some(1e-3),
        'u' | 'U' | 'µ' | 'μ' => Some(1e-6),
        'n' | 'N' => Some(1e-9),
        'p' => Some(1e-12),
        'f' => Some(1e-15),
        'a' => Some(1e-18),
        'z' => Some(1e-21),
        'y' => Some(1e-24),
        'r' => Some(1e-27),
        'q' => Some(1e-30),
        _ => None,
    }
}

/// parses a post-number alpha run as (scale, unit).
pub(crate) fn parse_spice_suffix(alpha: &str) -> Option<(f64, String)> {
    if let Some((scale, "")) = split_prefix(alpha) {
        return Some((scale, String::new()));
    }
    if SPICE_UNITS.contains(&alpha) {
        return Some((1.0, named(alpha)));
    }
    let (scale, unit) = split_prefix(alpha)?;
    SPICE_UNITS.contains(&unit).then(|| (scale, named(unit)))
}

fn named(unit: &str) -> String {
    match unit {
        "Ω" => "ohm".to_string(),
        other => other.to_string(),
    }
}

fn split_prefix(alpha: &str) -> Option<(f64, &str)> {
    if let Some(rest) = alpha.strip_prefix(RONNA) {
        return Some((1e27, rest));
    }
    let first = alpha.chars().next()?;
    spice_prefix_scale(first).map(|scale| (scale, &alpha[first.len_utf8()..]))
}
