use std::path::{Path, PathBuf};

use acord_viewport::{disk, sidecar};

pub struct Loaded {
    pub text: String,
    pub archive: Option<Vec<u8>>,
}

pub enum Unread {
    NotText,
    NotRead,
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

pub fn read(path: &Path, notes_dir: &Path) -> Result<Loaded, Unread> {
    let bytes = std::fs::read(path).map_err(|_| Unread::NotRead)?;
    let (text, archive) = match is_note(path, notes_dir) {
        true => sidecar::extract_from_md(&bytes),
        false => (bytes, std::fs::read(external_archive(path, notes_dir)).ok()),
    };
    let text = disk::readable_text(text).ok_or(Unread::NotText)?;
    let text = match is_csv(path) {
        true => disk::csv_to_table(&text),
        false => text,
    };
    Ok(Loaded { text, archive: archive.filter(|a| !a.is_empty()) })
}

pub fn write(path: &Path, text: &str, archive: Option<&[u8]>, notes_dir: &Path) -> Result<(), String> {
    let in_library = is_note(path, notes_dir);
    let body = match is_csv(path) {
        true => disk::table_to_csv(text),
        false => text.to_string(),
    };
    let bytes = match (archive, in_library) {
        (Some(archive), true) => sidecar::embed_in_md(body.as_bytes(), archive),
        _ => body.into_bytes(),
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
