pub(crate) const SPICE_UNITS: &[&str] = &["F", "H", "HZ", "V", "A", "W", "R", "OHM", "S", "J"];

pub(crate) fn spice_prefix_scale(c: char) -> Option<f64> {
    match c {
        'm' | 'M' => Some(1e-3),
        'u' | 'U' | 'µ' | 'μ' => Some(1e-6),
        'n' | 'N' => Some(1e-9),
        'p' | 'P' => Some(1e-12),
        _ => None,
    }
}

/// parses a post-number alpha run as (scale, unit_uppercase).
pub(crate) fn parse_spice_suffix(alpha: &str) -> Option<(f64, String)> {
    if alpha.is_empty() {
        return None;
    }
    let normalized: String = alpha.chars().map(|c| match c {
        'µ' | 'μ' => 'U',
        c => c.to_ascii_uppercase(),
    }).collect();

    if normalized.len() == 1 {
        let first = alpha.chars().next().unwrap();
        if let Some(scale) = spice_prefix_scale(first) {
            return Some((scale, String::new()));
        }
    }
    if SPICE_UNITS.iter().any(|u| *u == normalized) {
        return Some((1.0, normalized));
    }
    let first = alpha.chars().next().unwrap();
    if let Some(scale) = spice_prefix_scale(first) {
        let rest: String = normalized.chars().skip(1).collect();
        if SPICE_UNITS.iter().any(|u| *u == rest) {
            return Some((scale, rest));
        }
    }
    None
}
