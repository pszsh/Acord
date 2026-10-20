//! Embedded sidecar archive: rich table metadata stored as a zip inside the .md file.

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const ARCHIVE_OPEN: &str = "<!-- acord-archive";
const ARCHIVE_CLOSE: &str = "-->";

const CONFIG_ENTRY: &str = "config.toml";
const SRC_DIR: &str = "src/";
fn archive_epoch() -> zip::DateTime {
    zip::DateTime::from_date_and_time(1980, 1, 1, 0, 0, 0).expect("archive epoch")
}

/// top-level versioned schema of the sidecar config.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Sidecar {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub tables: HashMap<String, TableSidecar>,
    /// persisted window mode ("live", "editor", "view")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render_mode: Option<String>,
    /// per-object layout mode and absolute placement, keyed by stable id
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub placements: HashMap<String, PlacementSidecar>,
}

/// one object's persisted mode and absolute box
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PlacementSidecar {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<f32>,
}

fn default_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TableSidecar {
    #[serde(default)]
    pub col_widths: Vec<f32>,
    #[serde(default)]
    pub row_heights: HashMap<String, f32>,
    #[serde(default)]
    pub cells: HashMap<String, CellSidecar>,
    #[serde(default)]
    pub formulas: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CellSidecar {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreground: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
}

/// reads sidecar TOML, defaulting on parse error.
pub struct SidecarReader {
    inner: Sidecar,
}

impl SidecarReader {
    pub fn from_toml(text: &str) -> Self {
        let inner: Sidecar = toml::from_str(text).unwrap_or_default();
        Self { inner }
    }

    pub fn empty() -> Self {
        Self { inner: Sidecar::default() }
    }

    pub fn table(&self, id: &str) -> Option<&TableSidecar> {
        self.inner.tables.get(id)
    }
}

/// accumulates sidecar entries during a save pass, flushing to TOML or None.
pub struct SidecarWriter {
    inner: Sidecar,
}

impl SidecarWriter {
    pub fn new() -> Self {
        Self {
            inner: Sidecar {
                version: 1,
                tables: HashMap::new(),
                ..Default::default()
            },
        }
    }

    pub fn put_table(&mut self, id: String, data: TableSidecar) {
        self.inner.tables.insert(id, data);
    }

    /// serializes to TOML, or None when empty.
    pub fn flush(self) -> Option<String> {
        if self.inner.tables.is_empty() {
            return None;
        }
        toml::to_string_pretty(&self.inner).ok()
    }
}

impl Default for SidecarWriter {
    fn default() -> Self {
        Self::new()
    }
}

// ----------------------------------------------------------------------------
// Embedded archive: split markdown text into (body, optional sidecar)
// ----------------------------------------------------------------------------

/// markdown body with the archive comment stripped, plus parsed sidecar config.
pub struct LoadedDoc {
    pub markdown: String,
    pub sidecar: Option<Sidecar>,
}

/// extracts an embedded archive comment, degrading gracefully on any failure.
pub fn extract_archive(text: &str) -> LoadedDoc {
    let Some(open_idx) = text.rfind(ARCHIVE_OPEN) else {
        return LoadedDoc {
            markdown: text.to_string(),
            sidecar: None,
        };
    };
    // The closing `-->` must come AFTER the opener.
    let after_open = open_idx + ARCHIVE_OPEN.len();
    let Some(rel_close) = text[after_open..].find(ARCHIVE_CLOSE) else {
        return LoadedDoc {
            markdown: text.to_string(),
            sidecar: None,
        };
    };
    let close_idx = after_open + rel_close;
    let payload = text[after_open..close_idx].trim();

    let body = strip_trailing_blank_lines(text[..open_idx].trim_end_matches('\n'));

    let parsed = decode_archive_payload(payload);
    LoadedDoc {
        markdown: body,
        sidecar: parsed,
    }
}

/// single block source file written to src/ inside the archive zip.
pub struct BlockFile {
    pub filename: String,
    pub content: String,
}

/// builds archive zip bytes from sidecar metadata and block files, None when both empty.
pub fn build_archive_bytes(sidecar: &Sidecar, block_files: &[BlockFile]) -> Option<Vec<u8>> {
    if sidecar.tables.is_empty()
        && sidecar.placements.is_empty()
        && sidecar.render_mode.is_none()
        && block_files.is_empty()
    {
        return None;
    }
    let toml_text = toml::to_string_pretty(sidecar).ok()?;
    write_zip(&toml_text, block_files).ok()
}

/// parses zip bytes back into a Sidecar.
pub fn extract_archive_bytes(bytes: &[u8]) -> Option<Sidecar> {
    let toml_text = read_zip(bytes)?;
    toml::from_str::<Sidecar>(&toml_text).ok()
}

/// binary sentinel separating markdown from appended raw zip bytes.
pub const BINARY_SENTINEL: &[u8] = b"\n\x00ACORD-ARCHIVE\x00\n";

/// appends raw zip bytes after the markdown body, separated by BINARY_SENTINEL.
pub fn embed_in_md(markdown: &[u8], archive: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(markdown.len() + BINARY_SENTINEL.len() + archive.len());
    out.extend_from_slice(markdown);
    if !markdown.ends_with(b"\n") {
        out.push(b'\n');
    }
    out.extend_from_slice(BINARY_SENTINEL);
    out.extend_from_slice(archive);
    out
}

/// splits raw file bytes on BINARY_SENTINEL, returning (text_bytes, optional zip bytes).
pub fn extract_from_md(bytes: &[u8]) -> (Vec<u8>, Option<Vec<u8>>) {
    if let Some(idx) = rfind_subslice(bytes, BINARY_SENTINEL) {
        let text = bytes[..idx].to_vec();
        let archive_start = idx + BINARY_SENTINEL.len();
        let archive = bytes[archive_start..].to_vec();
        return (text, Some(archive));
    }
    (bytes.to_vec(), None)
}

fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

/// legacy embed format: base64-encoded zip inside an HTML comment.
pub fn embed_archive(markdown: &str, sidecar: &Sidecar, block_files: &[BlockFile]) -> String {
    let Some(zip_bytes) = build_archive_bytes(sidecar, block_files) else {
        return markdown.to_string();
    };
    let encoded = B64.encode(&zip_bytes);
    let wrapped = wrap_base64(&encoded, 76);

    let mut out = markdown.trim_end_matches('\n').to_string();
    out.push_str("\n\n");
    out.push_str(ARCHIVE_OPEN);
    out.push('\n');
    out.push_str(&wrapped);
    out.push('\n');
    out.push_str(ARCHIVE_CLOSE);
    out.push('\n');
    out
}

fn strip_trailing_blank_lines(s: &str) -> String {
    let mut end = s.len();
    let bytes = s.as_bytes();
    while end > 0 {
        let line_end = end;
        let mut line_start = end;
        while line_start > 0 && bytes[line_start - 1] != b'\n' {
            line_start -= 1;
        }
        let line = &s[line_start..line_end];
        if line.trim().is_empty() {
            end = if line_start == 0 { 0 } else { line_start - 1 };
        } else {
            break;
        }
    }
    s[..end].to_string()
}

fn decode_archive_payload(payload: &str) -> Option<Sidecar> {
    let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    let zip_bytes = B64.decode(cleaned.as_bytes()).ok()?;
    let toml_text = read_zip(&zip_bytes)?;
    toml::from_str::<Sidecar>(&toml_text).ok()
}

fn write_zip(toml_text: &str, block_files: &[BlockFile]) -> Result<Vec<u8>, String> {
    let total_bytes = toml_text.len()
        + block_files.iter().map(|f| f.filename.len() + f.content.len()).sum::<usize>();
    let mut buf: Vec<u8> = Vec::with_capacity(total_bytes + 512);
    {
        let cursor = Cursor::new(&mut buf);
        let mut zip = ZipWriter::new(cursor);
        let opts: SimpleFileOptions = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(archive_epoch());

        if !toml_text.is_empty() {
            zip.start_file(CONFIG_ENTRY, opts)
                .map_err(|e| format!("zip start_file config: {}", e))?;
            zip.write_all(toml_text.as_bytes())
                .map_err(|e| format!("zip write config: {}", e))?;
        }

        for file in block_files {
            let path = format!("{}{}", SRC_DIR, file.filename);
            zip.start_file(path, opts)
                .map_err(|e| format!("zip start_file {}: {}", file.filename, e))?;
            zip.write_all(file.content.as_bytes())
                .map_err(|e| format!("zip write {}: {}", file.filename, e))?;
        }

        zip.finish()
            .map_err(|e| format!("zip finish: {}", e))?;
    }
    Ok(buf)
}

const MOST_CONFIG: u64 = 64 * 1024 * 1024;

fn read_zip(bytes: &[u8]) -> Option<String> {
    let cursor = Cursor::new(bytes);
    let mut zip = ZipArchive::new(cursor).ok()?;
    let entry = zip.by_name(CONFIG_ENTRY).ok()?;
    let mut text = String::new();
    entry.take(MOST_CONFIG + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MOST_CONFIG).then_some(text)
}

fn wrap_base64(s: &str, width: usize) -> String {
    if width == 0 || s.len() <= width {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + s.len() / width);
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let end = (i + width).min(bytes.len());
        // base64 byte offsets equal char offsets
        out.push_str(&s[i..end]);
        if end < bytes.len() {
            out.push('\n');
        }
        i = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_is_read_up_to_its_cap_and_one_past_it_is_refused() {
        let read = |config: &str| read_zip(&write_zip(config, &[]).expect("the archive is written"));
        let past = " ".repeat(MOST_CONFIG as usize + 1);
        assert_eq!([read("a = 1\n"), read(&past)], [Some("a = 1\n".to_string()), None]);
    }

    fn sample_sidecar() -> Sidecar {
        let mut tables = HashMap::new();
        tables.insert(
            "t1".to_string(),
            TableSidecar {
                col_widths: vec![100.0, 200.0, 150.0],
                row_heights: HashMap::new(),
                cells: HashMap::new(),
                formulas: HashMap::new(),
            },
        );
        Sidecar { version: 1, tables, ..Default::default() }
    }

    #[test]
    fn round_trip_embed_extract() {
        let body = "# Hello\n\nSome text.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
        let sidecar = sample_sidecar();
        let with_archive = embed_archive(body, &sidecar, &[]);
        assert!(with_archive.contains(ARCHIVE_OPEN));
        assert!(with_archive.contains(ARCHIVE_CLOSE));

        let loaded = extract_archive(&with_archive);
        assert_eq!(loaded.markdown.trim_end(), body.trim_end());
        let parsed = loaded.sidecar.expect("sidecar should round-trip");
        assert_eq!(parsed.tables.len(), 1);
        let t1 = &parsed.tables["t1"];
        assert_eq!(t1.col_widths, vec![100.0, 200.0, 150.0]);
    }

    #[test]
    fn empty_sidecar_skips_embed() {
        let body = "Just some markdown.\n";
        let empty = Sidecar::default();
        let out = embed_archive(body, &empty, &[]);
        assert_eq!(out, body);
        assert!(!out.contains("acord-archive"));
    }

    #[test]
    fn extract_with_no_archive() {
        let body = "# Plain doc\n\nNo archive here.";
        let loaded = extract_archive(body);
        assert_eq!(loaded.markdown, body);
        assert!(loaded.sidecar.is_none());
    }

    #[test]
    fn extract_with_corrupt_payload_recovers_markdown() {
        let doc = "# Body\n\nstuff\n\n<!-- acord-archive\nnot-actually-base64!!!\n-->\n";
        let loaded = extract_archive(doc);
        assert!(loaded.markdown.contains("# Body"));
        assert!(loaded.markdown.contains("stuff"));
        assert!(loaded.sidecar.is_none());
    }

    #[test]
    fn round_trip_preserves_complex_metadata() {
        let mut tables = HashMap::new();
        let mut cells = HashMap::new();
        cells.insert(
            "A1".to_string(),
            CellSidecar {
                background: Some("#ff0000".into()),
                foreground: Some("#ffffff".into()),
                font_weight: Some("bold".into()),
                align: Some("center".into()),
            },
        );
        let mut row_heights = HashMap::new();
        row_heights.insert("2".to_string(), 48.0);
        let mut formulas = HashMap::new();
        formulas.insert("B3".to_string(), "=SUM(A1:A10)".to_string());
        tables.insert(
            "t1".to_string(),
            TableSidecar {
                col_widths: vec![80.0, 120.0],
                row_heights,
                cells,
                formulas,
            },
        );
        let sc = Sidecar { version: 1, tables, ..Default::default() };

        let body = "# Doc\n";
        let embedded = embed_archive(body, &sc, &[]);
        let loaded = extract_archive(&embedded);
        let parsed = loaded.sidecar.unwrap();

        let t = &parsed.tables["t1"];
        assert_eq!(t.col_widths, vec![80.0, 120.0]);
        assert_eq!(t.row_heights["2"], 48.0);
        assert_eq!(t.cells["A1"].background.as_deref(), Some("#ff0000"));
        assert_eq!(t.formulas["B3"], "=SUM(A1:A10)");
    }

    #[test]
    fn embed_does_not_double_blank_line() {
        // Body that already ends with newlines should round-trip cleanly.
        let body = "Line\n\n\n";
        let sc = sample_sidecar();
        let embedded = embed_archive(body, &sc, &[]);
        let loaded = extract_archive(&embedded);
        // Trailing blank lines around the archive should not accumulate.
        assert_eq!(loaded.markdown.trim_end(), "Line");
    }
}

#[cfg(test)]
mod archive_bytes {
    use super::*;

    #[test]
    fn identical_content_yields_identical_bytes() {
        let sc = Sidecar::default();
        let files = vec![BlockFile {
            filename: "a.cord".into(),
            content: "let x = 1".into(),
        }];
        let first = build_archive_bytes(&sc, &files).expect("first");
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let second = build_archive_bytes(&sc, &files).expect("second");
        assert_eq!(first, second);
    }

    #[test]
    fn changed_content_yields_different_bytes() {
        let sc = Sidecar::default();
        let one = build_archive_bytes(&sc, &[BlockFile {
            filename: "a.cord".into(),
            content: "let x = 1".into(),
        }]).expect("one");
        let two = build_archive_bytes(&sc, &[BlockFile {
            filename: "a.cord".into(),
            content: "let x = 2".into(),
        }]).expect("two");
        assert_ne!(one, two);
    }
}
