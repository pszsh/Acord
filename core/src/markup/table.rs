use std::ops::Range;

use super::style::scan_tag;

pub fn is_table_start(lines: &[&str], idx: usize) -> bool {
    if idx + 1 >= lines.len() {
        return false;
    }
    let line = lines[idx].trim();
    let next = lines[idx + 1].trim();
    if !line.starts_with('|') || !next.starts_with('|') {
        return false;
    }
    let inner = next.strip_prefix('|').unwrap_or(next);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner.split('|').all(|seg| {
        let s = seg.trim();
        !s.is_empty() && s.chars().all(|c| c == '-' || c == ':')
    })
}

pub fn table_end(lines: &[&str], start: usize) -> usize {
    let mut end = start + 2;
    while end < lines.len() {
        let trimmed = lines[end].trim();
        if trimmed.is_empty() || !trimmed.contains('|') {
            break;
        }
        end += 1;
    }
    end
}

fn trimmed(line: &str, range: Range<usize>) -> Range<usize> {
    let slice = &line[range.clone()];
    let start = range.start + (slice.len() - slice.trim_start().len());
    start..(range.start + slice.trim_end().len()).max(start)
}

pub fn cell_ranges(line: &str) -> Vec<Range<usize>> {
    let lead = line.len() - line.trim_start().len();
    let end = lead + line.trim().len();
    let bytes = line.as_bytes();
    let mut start = lead + usize::from(bytes.get(lead) == Some(&b'|'));
    let mut cells = Vec::new();
    let mut i = start;
    while i < end {
        match bytes[i] {
            b'\\' => match scan_tag(&line[..end], i) {
                Some(tag) => i = tag.range.end,
                None => i += 2,
            },
            b'|' => {
                cells.push(trimmed(line, start..i));
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < end && !line[start..end].trim().is_empty() {
        cells.push(trimmed(line, start..end));
    }
    cells
}

pub fn cell_text(line: &str, range: Range<usize>) -> String {
    line[range].replace("\\|", "|")
}

pub fn split_row(line: &str) -> Vec<String> {
    cell_ranges(line).into_iter().map(|r| cell_text(line, r)).collect()
}
