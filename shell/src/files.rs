use std::path::{Path, PathBuf};

use acord_core::encoding::{self, Layout};
use acord_viewport::{disk, sidecar};

pub struct Loaded {
    pub text: String,
    pub layout: Layout,
    pub archive: Option<Vec<u8>>,
}

pub fn is_note(path: &Path, notes_dir: &Path) -> bool {
    let markdown = path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdown"));
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    markdown && canonical(path).starts_with(canonical(notes_dir))
}

pub fn is_csv(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("csv"))
}

fn external_archive(path: &Path, notes_dir: &Path) -> PathBuf {
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let flattened: String = canonical
        .to_string_lossy()
        .trim_start_matches(['/', '\\'])
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' => '.',
            _ => c,
        })
        .collect();
    notes_dir.join(".external").join(format!("{flattened}.acord"))
}

fn as_table(path: &Path, layout: Layout) -> bool {
    is_csv(path) && matches!(layout, Layout::Text(_))
}

pub fn read(path: &Path, notes_dir: &Path) -> std::io::Result<Loaded> {
    let bytes = std::fs::read(path)?;
    let (body, archive) = match is_note(path, notes_dir) {
        true => sidecar::extract_from_md(&bytes),
        false => (bytes, std::fs::read(external_archive(path, notes_dir)).ok()),
    };
    let (text, layout) = encoding::open(&body);
    let text = match as_table(path, layout) {
        true => disk::csv_to_table(&text),
        false => text,
    };
    Ok(Loaded { text, layout, archive: archive.filter(|a| !a.is_empty()) })
}

pub fn write(path: &Path, text: &str, layout: Layout, archive: Option<&[u8]>, notes_dir: &Path) -> Result<(), String> {
    let in_library = is_note(path, notes_dir);
    let body = match as_table(path, layout) {
        true => disk::table_to_csv(text),
        false => text.to_string(),
    };
    let body = layout.encode(&body)?;
    let bytes = match (archive, in_library) {
        (Some(archive), true) => sidecar::embed_in_md(&body, archive),
        _ => body,
    };
    acord_core::persist::write_document(path, &bytes).map_err(|refused| refused.to_string())?;
    if !in_library {
        write_external_archive(path, archive, notes_dir);
    }
    Ok(())
}

fn write_external_archive(path: &Path, archive: Option<&[u8]>, notes_dir: &Path) {
    let companion = external_archive(path, notes_dir);
    match archive {
        Some(bytes) => {
            if let Some(parent) = companion.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&companion, bytes);
        }
        None => {
            let _ = std::fs::remove_file(&companion);
        }
    }
}

pub fn display_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
