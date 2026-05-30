/// checks the source for a use ring or use ring::name declaration.
pub(crate) fn source_enables_ring(src: &str) -> bool {
    src.lines().any(|l| {
        let t = l.trim();
        if t == "use ring" { return true; }
        if let Some(rest) = t.strip_prefix("use ring::") {
            !rest.is_empty() && rest.chars().all(|c| c.is_alphanumeric() || c == '_')
        } else {
            false
        }
    })
}
