use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inline {
    Marker,
    Bold,
    Italic,
    BoldItalic,
    Code,
    LinkText,
    LinkUrl,
    Note,
}

pub fn inline_spans(text: &str, base: usize) -> Vec<(Range<usize>, Inline)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut spans = Vec::new();
    let mut i = 0;

    while i < len {
        if bytes[i] == b'\\' && i + 1 < len && is_md_punctuation(bytes[i + 1]) {
            i += 2;
            continue;
        }

        if bytes[i] == b'[' && let Some(end) = note_end(text, i) {
            spans.push((base + i..base + end, Inline::Note));
            i = end;
            continue;
        }

        if i + 2 < len && bytes[i] == b'*' && bytes[i + 1] == b'*' && bytes[i + 2] == b'*'
            && let Some(end) = find_triple_star(bytes, i + 3)
        {
            spans.push((base + i..base + i + 3, Inline::Marker));
            spans.push((base + end..base + end + 3, Inline::Marker));
            if i + 3 < end {
                spans.push((base + i..base + end + 3, Inline::BoldItalic));
            }
            i = end + 3;
            continue;
        }

        if i + 1 < len && bytes[i] == b'*' && bytes[i + 1] == b'*'
            && let Some(end) = find_closing(bytes, i + 2, b'*', b'*')
        {
            spans.push((base + i..base + i + 2, Inline::Marker));
            spans.push((base + end..base + end + 2, Inline::Marker));
            if i + 2 < end {
                let inner = inline_spans(&text[i + 2..end], base + i + 2);
                if inner.is_empty() {
                    spans.push((base + i..base + end + 2, Inline::Bold));
                } else {
                    spans.push((base + i..base + i + 2, Inline::Bold));
                    for (r, kind) in inner {
                        let kind = if kind == Inline::Italic { Inline::BoldItalic } else { kind };
                        spans.push((r, kind));
                    }
                    spans.push((base + end..base + end + 2, Inline::Bold));
                }
            }
            i = end + 2;
            continue;
        }

        if bytes[i] == b'*' && (i + 1 >= len || bytes[i + 1] != b'*')
            && let Some(end) = find_single_closing(text, i + 1, b'*')
            && end > i + 1 && bytes[end - 1] != b'*'
        {
            spans.push((base + i..base + i + 1, Inline::Marker));
            spans.push((base + end..base + end + 1, Inline::Marker));
            if i + 1 < end {
                spans.push((base + i..base + end + 1, Inline::Italic));
            }
            i = end + 1;
            continue;
        }

        if bytes[i] == b'`' {
            let tick_count = count_backticks(bytes, i);
            if let Some(end) = find_backtick_close(bytes, i + tick_count, tick_count) {
                spans.push((base + i..base + i + tick_count, Inline::Marker));
                if i + tick_count < end {
                    spans.push((base + i + tick_count..base + end, Inline::Code));
                }
                spans.push((base + end..base + end + tick_count, Inline::Marker));
                i = end + tick_count;
                continue;
            }
        }

        if bytes[i] == b'[' && let Some((text_end, url_end)) = find_link(bytes, i) {
            spans.push((base + i..base + i + 1, Inline::Marker));
            if i + 1 < text_end {
                spans.push((base + i + 1..base + text_end, Inline::LinkText));
            }
            spans.push((base + text_end..base + text_end + 2, Inline::Marker));
            if text_end + 2 < url_end {
                spans.push((base + text_end + 2..base + url_end, Inline::LinkUrl));
            }
            spans.push((base + url_end..base + url_end + 1, Inline::Marker));
            i = url_end + 1;
            continue;
        }

        i += 1;
    }

    spans
}

pub fn note_end(text: &str, open: usize) -> Option<usize> {
    let rest = &text[open..];
    if let Some(label) = rest.strip_prefix("[^") {
        let close = label.find(']')?;
        let after = label.as_bytes().get(close + 1);
        return (close > 0 && after != Some(&b':')).then_some(open + 2 + close + 1);
    }
    if !rest.starts_with("[*") || rest.starts_with("[*]") {
        return None;
    }
    let close = matching_bracket(text, open)?;
    let after = text.as_bytes().get(close + 1);
    let is_link = matches!(after, Some(b'(' | b'[' | b':'));
    (!is_link && !text[open + 2..close].trim().is_empty()).then_some(close + 1)
}

pub fn matching_bracket(text: &str, open: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_md_punctuation(b: u8) -> bool {
    matches!(b, b'\\' | b'`' | b'*' | b'_' | b'{' | b'}' | b'[' | b']'
        | b'(' | b')' | b'#' | b'+' | b'-' | b'.' | b'!' | b'|')
}

fn find_triple_star(bytes: &[u8], start: usize) -> Option<usize> {
    (start..bytes.len().saturating_sub(2)).find(|&i| bytes[i] == b'*' && bytes[i + 1] == b'*' && bytes[i + 2] == b'*')
}

fn count_backticks(bytes: &[u8], start: usize) -> usize {
    bytes[start..].iter().take_while(|&&b| b == b'`').count()
}

fn find_backtick_close(bytes: &[u8], start: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    (start..=bytes.len().saturating_sub(count)).find(|&i| count_backticks(bytes, i) == count)
}

fn find_closing(bytes: &[u8], start: usize, c1: u8, c2: u8) -> Option<usize> {
    (start..bytes.len().saturating_sub(1)).find(|&i| bytes[i] == c1 && bytes[i + 1] == c2)
}

fn find_single_closing(text: &str, start: usize, ch: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'[' && let Some(end) = note_end(text, i) {
            i = end;
            continue;
        }
        if bytes[i] == ch {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_link(bytes: &[u8], open: usize) -> Option<(usize, usize)> {
    let mut i = open + 1;
    while i < bytes.len() {
        if bytes[i] == b']' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'(' {
                let url_end = (i + 2..bytes.len()).find(|&j| bytes[j] == b')')?;
                return Some((i, url_end));
            }
            return None;
        }
        if bytes[i] == b'\n' {
            return None;
        }
        i += 1;
    }
    None
}
