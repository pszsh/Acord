use std::ops::Range;

/// a single highlighted preview line with byte-range spans and a markdown heading level.
#[derive(Debug, Clone)]
pub struct PreviewLine {
    pub text: String,
    pub spans: Vec<(Range<usize>, u8)>,
    pub heading: Option<u8>,
}

/// highlights source line-by-line with a fresh per-preview user-ident rainbow.
pub fn highlight_preview(source: &str) -> Vec<PreviewLine> {
    crate::syntax::shown_lines(source, "rust", crate::syntax::scan_user_idents_in(source), false)
        .into_iter()
        .map(|line| PreviewLine { heading: parse_heading_level(&line.text), text: line.text, spans: line.spans })
        .collect()
}

/// returns the markdown heading level of the line, capped at 3, or none.
fn parse_heading_level(line: &str) -> Option<u8> {
    let trimmed = line.trim_start();
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() || bytes[0] != b'#' {
        return None;
    }
    let mut level = 0usize;
    while level < bytes.len() && bytes[level] == b'#' {
        level += 1;
    }
    if level == 0 || level > 3 {
        return None;
    }
    if level < bytes.len() && bytes[level] == b' ' {
        Some(level as u8)
    } else {
        None
    }
}
