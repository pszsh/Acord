#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

/// a compiler diagnostic at its primary span in the program's source; lines and columns count from 1,
/// columns in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub level: Level,
    pub message: String,
    pub label: Option<String>,
    pub line: usize,
    pub column_start: usize,
    pub column_end: usize,
    pub rendered: String,
}

fn at_primary_span(record: &serde_json::Value, source: &str) -> Option<Diagnostic> {
    let level = match record["level"].as_str()? {
        "error" => Level::Error,
        "warning" => Level::Warning,
        _ => return None,
    };
    let span = record["spans"].as_array()?.iter().find(|span| span["is_primary"] == true && span["file_name"] == source)?;
    let line = span["line_start"].as_u64()? as usize;
    let column_start = span["column_start"].as_u64()? as usize;
    let column_end = match span["line_end"].as_u64()? as usize == line {
        true => span["column_end"].as_u64()? as usize,
        false => span["text"].get(0).and_then(|text| text["text"].as_str()).map_or(column_start, |text| text.chars().count() + 1),
    };
    Some(Diagnostic {
        level,
        message: record["message"].as_str()?.to_string(),
        label: span["label"].as_str().map(str::to_string),
        line,
        column_start,
        column_end,
        rendered: record["rendered"].as_str().unwrap_or("").to_string(),
    })
}

/// the diagnostics among rustc's JSON records whose primary span lies in `source`.
pub fn in_source(records: &str, source: &str) -> Vec<Diagnostic> {
    records
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|record| at_primary_span(&record, source))
        .collect()
}

const COMPILER_BUG: &str = "error: internal compiler error";

pub fn compiler_bug(records: &str) -> Option<String> {
    records
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|record| record["level"] == COMPILER_BUG)
        .and_then(|record| record["message"].as_str().map(|message| format!("compiler bug: {message}")))
}
