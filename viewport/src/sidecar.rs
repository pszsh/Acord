use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wrote_main: bool,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_is_read_up_to_its_cap_and_one_past_it_is_refused() {
        let read = |config: &str| read_zip(&write_zip(config, &[]).expect("the archive is written"));
        let past = " ".repeat(MOST_CONFIG as usize + 1);
        assert_eq!([read("a = 1\n"), read(&past)], [Some("a = 1\n".to_string()), None]);
    }
}

#[cfg(test)]
mod archive_bytes {
    use super::*;

    #[test]
    fn identical_content_yields_identical_bytes() {
        let sc = Sidecar::default();
        let files = vec![BlockFile {
            filename: "a.a".into(),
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
            filename: "a.a".into(),
            content: "let x = 1".into(),
        }]).expect("one");
        let two = build_archive_bytes(&sc, &[BlockFile {
            filename: "a.a".into(),
            content: "let x = 2".into(),
        }]).expect("two");
        assert_ne!(one, two);
    }
}
