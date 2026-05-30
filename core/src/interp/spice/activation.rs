/// checks the source for a use spice or use spice::item declaration.
pub(crate) fn source_enables_spice(src: &str) -> bool {
    src.lines().any(|l| {
        let t = l.trim();
        if t == "use spice" { return true; }
        if let Some(rest) = t.strip_prefix("use spice::") {
            !rest.is_empty() && rest.chars().all(|c| c.is_alphanumeric() || c == '_')
        } else {
            false
        }
    })
}
