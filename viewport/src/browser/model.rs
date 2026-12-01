use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::preview::{highlight_preview, PreviewLine};

const SUPPORTED_EXTS: &[&str] = &["md", "txt", "markdown", "mdown"];
const PREVIEW_LINES: usize = 16;
const PROBE_LIMIT: usize = 65536;
const PREVIEW_LINE_LIMIT: usize = 220;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserItemKind {
    File,
    Folder,
}

#[derive(Debug, Clone)]
pub struct BrowserItem {
    pub path: PathBuf,
    pub name: String,
    pub kind: BrowserItemKind,
    pub modified: SystemTime,
    pub preview: String,
    pub preview_lines: Vec<PreviewLine>,
}

pub fn list_directory(dir: &Path, known: &[BrowserItem]) -> Vec<BrowserItem> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let unchanged = |path: &Path, modified: SystemTime| {
        known.iter().find(|item| item.kind == BrowserItemKind::File && item.path == path && item.modified == modified)
    };
    let mut folders: Vec<BrowserItem> = Vec::new();
    let mut files: Vec<BrowserItem> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') { continue; }
        let Ok(meta) = entry.metadata() else { continue };
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if meta.is_dir() {
            folders.push(BrowserItem {
                path: path.clone(),
                name,
                kind: BrowserItemKind::Folder,
                modified,
                preview: folder_summary(&path),
                preview_lines: Vec::new(),
            });
        } else {
            let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
            if !SUPPORTED_EXTS.iter().any(|e| *e == ext) { continue; }
            let display = path.file_stem().and_then(|s| s.to_str()).map(str::to_string).unwrap_or(name);
            let (preview, preview_lines) = match unchanged(&path, modified) {
                Some(item) => (item.preview.clone(), item.preview_lines.clone()),
                None => (String::new(), Vec::new()),
            };
            files.push(BrowserItem {
                path: path.clone(),
                name: display,
                kind: BrowserItemKind::File,
                modified,
                preview,
                preview_lines,
            });
        }
    }
    folders.sort_by_key(|f| std::cmp::Reverse(f.modified));
    files.sort_by_key(|f| std::cmp::Reverse(f.modified));
    folders.extend(files);
    folders
}

pub fn fill_previews(items: &[BrowserItem], _known: &[BrowserItem]) -> Vec<BrowserItem> {
    items
        .iter()
        .map(|item| {
            if item.kind == BrowserItemKind::File && item.preview.is_empty() {
                let preview = file_preview(&item.path);
                let preview_lines = highlight_preview(&preview);
                BrowserItem { preview, preview_lines, ..item.clone() }
            } else {
                item.clone()
            }
        })
        .collect()
}

pub fn scan_directory(dir: &Path, known: &[BrowserItem]) -> Vec<BrowserItem> {
    fill_previews(&list_directory(dir, known), known)
}

pub fn file_preview(path: &Path) -> String {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else { return String::new() };
    let mut probe = vec![0u8; PROBE_LIMIT];
    let read = file.read(&mut probe).unwrap_or(0);
    probe.truncate(read);
    let (text_bytes, _) = crate::sidecar::extract_from_md(&probe);
    let text = String::from_utf8_lossy(&text_bytes);
    let body = strip_sidecar_archive(&text);
    if body_looks_blank(body) {
        return "(empty note)".to_string();
    }
    body.lines()
        .take(PREVIEW_LINES)
        .map(|line| truncate_line(line, PREVIEW_LINE_LIMIT))
        .collect::<Vec<_>>()
        .join("\n")
}

fn truncate_line(line: &str, limit: usize) -> String {
    if line.len() <= limit {
        return line.to_string();
    }
    let mut end = limit;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    line[..end].to_string()
}

pub fn folder_summary(dir: &Path) -> String {
    let Ok(entries) = std::fs::read_dir(dir) else { return "Empty".to_string() };
    let mut files = 0usize;
    let mut folders = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        if s.starts_with('.') { continue; }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            folders += 1;
        } else {
            let ext = entry.path()
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
            if SUPPORTED_EXTS.iter().any(|e| *e == ext) { files += 1; }
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if files > 0 {
        parts.push(format!("{} file{}", files, if files == 1 { "" } else { "s" }));
    }
    if folders > 0 {
        parts.push(format!("{} folder{}", folders, if folders == 1 { "" } else { "s" }));
    }
    if parts.is_empty() { "Empty".to_string() } else { parts.join(", ") }
}

#[derive(Serialize, Deserialize)]
struct CachedLine {
    text: String,
    spans: Vec<(usize, usize, u8)>,
    heading: Option<u8>,
}

#[derive(Serialize, Deserialize)]
struct CachedItem {
    path: PathBuf,
    name: String,
    is_file: bool,
    modified_ns: u64,
    preview: String,
    lines: Vec<CachedLine>,
}

#[derive(Default, Serialize, Deserialize)]
struct BrowserCache {
    dirs: std::collections::HashMap<PathBuf, Vec<CachedItem>>,
}

static CACHE_FILE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn cache_file() -> PathBuf {
    acord_core::persist::cache_dir().join("browser.json")
}

fn to_cached(item: &BrowserItem) -> CachedItem {
    CachedItem {
        path: item.path.clone(),
        name: item.name.clone(),
        is_file: item.kind == BrowserItemKind::File,
        modified_ns: item
            .modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0),
        preview: item.preview.clone(),
        lines: item
            .preview_lines
            .iter()
            .map(|l| CachedLine {
                text: l.text.clone(),
                spans: l.spans.iter().map(|(r, k)| (r.start, r.end, *k)).collect(),
                heading: l.heading,
            })
            .collect(),
    }
}

fn from_cached(c: &CachedItem) -> BrowserItem {
    let kind = if c.is_file { BrowserItemKind::File } else { BrowserItemKind::Folder };
    let preview_lines = c
        .lines
        .iter()
        .map(|l| {
            let text = truncate_line(&l.text, PREVIEW_LINE_LIMIT);
            let spans = l
                .spans
                .iter()
                .filter_map(|(s, e, k)| {
                    let end = (*e).min(text.len());
                    (*s < end).then_some((*s..end, *k))
                })
                .collect();
            PreviewLine { text, spans, heading: l.heading }
        })
        .collect();
    BrowserItem {
        path: c.path.clone(),
        name: c.name.clone(),
        kind,
        modified: SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(c.modified_ns),
        preview: c.preview.clone(),
        preview_lines,
    }
}

pub fn load_cache_entry(file: &Path, dir: &Path) -> Vec<BrowserItem> {
    let _held = CACHE_FILE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Ok(data) = std::fs::read_to_string(file) else { return Vec::new() };
    let Ok(cache) = serde_json::from_str::<BrowserCache>(&data) else { return Vec::new() };
    match cache.dirs.get(dir) {
        Some(items) => items.iter().map(from_cached).collect(),
        None => Vec::new(),
    }
}

pub fn save_cache_entry(file: &Path, dir: &Path, items: &[BrowserItem]) {
    let _held = CACHE_FILE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut cache: BrowserCache = std::fs::read_to_string(file)
        .ok()
        .and_then(|d| serde_json::from_str(&d).ok())
        .unwrap_or_default();
    cache.dirs.insert(dir.to_path_buf(), items.iter().map(to_cached).collect());
    cache.dirs.retain(|d, _| d.exists());
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(data) = serde_json::to_string(&cache) {
        let _ = std::fs::write(file, data);
    }
}

fn strip_sidecar_archive(text: &str) -> &str {
    match text.find("<!-- acord-archive") {
        Some(idx) => &text[..idx],
        None => text,
    }
}

/// detects bodies containing only whitespace, separator rows, or default-header tables.
fn body_looks_blank(body: &str) -> bool {
    let trimmed = body.trim();
    if trimmed.is_empty() { return true; }
    for raw in trimmed.lines() {
        let t = raw.trim();
        if t.is_empty() { continue; }
        if !t.starts_with('|') { return false; }
        let cells: Vec<&str> = t
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        let separator = !cells.is_empty()
            && cells.iter().all(|c| !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':'));
        if separator { continue; }
        let default_header = cells.iter().enumerate().all(|(i, c)| *c == format!("Header {}", i + 1));
        if cells.iter().all(|c| c.is_empty()) || default_header { continue; }
        return false;
    }
    true
}

pub fn rename(item_path: &Path, new_name: &str, is_file: bool) -> std::io::Result<PathBuf> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "empty name"));
    }
    let parent = item_path.parent().unwrap_or_else(|| Path::new(""));
    let dest = if is_file {
        let ext = item_path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext.is_empty() {
            parent.join(trimmed)
        } else {
            parent.join(format!("{}.{}", trimmed, ext))
        }
    } else {
        parent.join(trimmed)
    };
    if dest == item_path {
        return Ok(dest);
    }
    if dest.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "destination exists"));
    }
    std::fs::rename(item_path, &dest)?;
    Ok(dest)
}

pub fn is_document(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

pub fn create_document(parent: &Path) -> std::io::Result<PathBuf> {
    let dest = acord_core::persist::new_document_path(parent, "");
    let title = dest.file_stem().and_then(|s| s.to_str()).expect("a new document's name is its title");
    std::fs::write(&dest, format!("# {title}\n"))?;
    Ok(dest)
}

pub fn rename_document(document: &Path, title: &str) -> std::io::Result<PathBuf> {
    if title.trim().is_empty() {
        return Ok(document.to_path_buf());
    }
    retitle(document, title)?;
    acord_core::persist::follow_title(document, title)
}

pub fn followed(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    match path.strip_prefix(from) {
        Ok(rest) if rest.as_os_str().is_empty() => Some(to.to_path_buf()),
        Ok(rest) => Some(to.join(rest)),
        Err(_) => None,
    }
}

fn retitle(document: &Path, title: &str) -> std::io::Result<()> {
    let bytes = std::fs::read(document)?;
    std::fs::write(document, acord_core::persist::retitled(&bytes, title))
}

/// copies the file to a sibling with a name N.ext suffix, picking the lowest free N.
pub fn duplicate(item_path: &Path) -> std::io::Result<PathBuf> {
    let parent = item_path.parent().unwrap_or_else(|| Path::new(""));
    let stem = item_path.file_stem().and_then(|s| s.to_str()).unwrap_or("copy");
    let ext = item_path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let mut n = 1usize;
    let dest = loop {
        let candidate = if ext.is_empty() {
            parent.join(format!("{} {}", stem, n))
        } else {
            parent.join(format!("{} {}.{}", stem, n, ext))
        };
        if !candidate.exists() { break candidate; }
        n += 1;
    };
    std::fs::copy(item_path, &dest)?;
    Ok(dest)
}

pub fn move_into(item_path: &Path, folder: &Path) -> std::io::Result<PathBuf> {
    let name = item_path.file_name().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name")
    })?;
    let dest = folder.join(name);
    if dest.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "destination exists"));
    }
    std::fs::rename(item_path, &dest)?;
    Ok(dest)
}

/// bumps each path's mtime to sort immediately above the anchor in date-descending order.
pub fn reorder_before(items: &[PathBuf], anchor: &Path) -> std::io::Result<()> {
    let anchor_meta = std::fs::metadata(anchor)?;
    let anchor_mtime = anchor_meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let n = items.len();
    if n == 0 { return Ok(()); }
    let step_ms: u64 = (1000 / n.max(1) as u64).max(1);
    for (i, path) in items.iter().enumerate() {
        let offset_ms = (n - i) as u64 * step_ms;
        let new_time = anchor_mtime + std::time::Duration::from_millis(offset_ms);
        let ft = filetime::FileTime::from_system_time(new_time);
        let _ = filetime::set_file_mtime(path, ft);
    }
    Ok(())
}

/// bumps each path's mtime above every existing item in the parent, preserving drag order.
pub fn reorder_to_top(items: &[PathBuf], parent: &Path) -> std::io::Result<()> {
    let mut max_mtime = SystemTime::UNIX_EPOCH;
    if let Ok(entries) = std::fs::read_dir(parent) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata()
                && let Ok(t) = meta.modified()
                    && t > max_mtime { max_mtime = t; }
        }
    }
    let base = max_mtime.max(SystemTime::now() - std::time::Duration::from_secs(1));
    let n = items.len();
    if n == 0 { return Ok(()); }
    for (i, path) in items.iter().enumerate() {
        let new_time = base + std::time::Duration::from_millis((n - i) as u64 * 10 + 100);
        let ft = filetime::FileTime::from_system_time(new_time);
        let _ = filetime::set_file_mtime(path, ft);
    }
    Ok(())
}

pub fn create_folder(parent: &Path) -> std::io::Result<PathBuf> {
    let mut name = "New Folder".to_string();
    let mut n = 1usize;
    while parent.join(&name).exists() {
        n += 1;
        name = format!("New Folder {}", n);
    }
    let dest = parent.join(name);
    std::fs::create_dir(&dest)?;
    Ok(dest)
}

/// creates a fresh folder in parent and moves each item inside, skipping same-directory paths.
pub fn create_folder_with_items(parent: &Path, items: &[PathBuf]) -> std::io::Result<PathBuf> {
    let folder = create_folder(parent)?;
    for item in items {
        if item.parent() == Some(folder.as_path()) { continue; }
        let _ = move_into(item, &folder);
    }
    Ok(folder)
}

/// sends the path to the OS trash, falling back to permanent delete on unsupported platforms.
pub fn trash(item_path: &Path) -> std::io::Result<()> {
    match trash_crate_remove(item_path) {
        Ok(()) => Ok(()),
        Err(_) => {
            if item_path.is_dir() {
                std::fs::remove_dir_all(item_path)
            } else {
                std::fs::remove_file(item_path)
            }
        }
    }
}

#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
fn trash_crate_remove(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    trash::delete(path).map_err(|e| Box::new(e) as Box<dyn std::error::Error>)
}

#[cfg(any(target_os = "ios", not(feature = "native-shell")))]
fn trash_crate_remove(_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    Err("trash not available in embedded mode; falling back to permanent delete".into())
}

pub fn path_segments(current: &Path, root: &Path) -> Vec<(String, PathBuf)> {
    let mut segments: Vec<(String, PathBuf)> = Vec::new();
    let mut p = current.to_path_buf();
    while p != root && p.starts_with(root) {
        let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        segments.insert(0, (name, p.clone()));
        match p.parent() {
            Some(parent) => p = parent.to_path_buf(),
            None => break,
        }
    }
    segments.insert(0, ("Documents".to_string(), root.to_path_buf()));
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_body_detection() {
        assert!(body_looks_blank(""));
        assert!(body_looks_blank("   \n\n  "));
        assert!(body_looks_blank("| | |\n| - | - |\n| | |"));
        assert!(body_looks_blank("| Header 1 | Header 2 |\n| -------- | -------- |"));
        assert!(!body_looks_blank("hello"));
        assert!(!body_looks_blank("| a | b |\n| - | - |\n| 1 | 2 |"));
    }

    #[test]
    fn sidecar_strip() {
        let text = "body line\n\n<!-- acord-archive\nABCDEF\n-->\n";
        assert_eq!(strip_sidecar_archive(text), "body line\n\n");
        assert_eq!(strip_sidecar_archive("plain"), "plain");
    }

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
    }

    fn rewritten_preview(name: &str, modified_after: impl Fn(SystemTime) -> SystemTime) -> String {
        let dir = std::env::temp_dir().join("acord-browser-tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch folder is created");
        let note = dir.join("note.md");
        std::fs::write(&note, "first").expect("the note is written");
        let known = scan_directory(&dir, &[]);
        let modified = std::fs::metadata(&note).and_then(|m| m.modified()).expect("the note has a modified time");
        std::fs::write(&note, "second").expect("the note is rewritten");
        filetime::set_file_mtime(&note, filetime::FileTime::from_system_time(modified_after(modified)))
            .expect("the note's modified time is set");
        let rescanned = scan_directory(&dir, &known);
        let _ = std::fs::remove_dir_all(&dir);
        rescanned.first().map(|item| item.preview.clone()).unwrap_or_default()
    }

    #[test]
    fn a_note_whose_modified_time_is_unchanged_keeps_its_preview_without_being_read() {
        is(rewritten_preview("kept", |modified| modified), "first".to_string(), "the preview after a rewrite that kept the time")
            .expect("the note's modified time is the one already known, so the known preview stands");

        is(rewritten_preview("moved", |modified| modified + std::time::Duration::from_secs(1)), "first".to_string(), "the preview after a rewrite that moved the time")
            .expect_err("a note modified since it was last read is read again and shows what it says now");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("acord-browser-tests").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch folder is created");
        dir
    }

    #[test]
    fn a_new_document_takes_the_first_free_untitled_name_and_is_titled_with_it() {
        let dir = scratch("new-document");
        let first = create_document(&dir).expect("the first document is created");
        let second = create_document(&dir).expect("the second document is created");
        let made = [&first, &second].map(|path| {
            (path.file_name().map(|n| n.to_string_lossy().into_owned()), std::fs::read_to_string(path).ok())
        });
        let _ = std::fs::remove_dir_all(&dir);
        is(
            made,
            [
                (Some("Untitled.md".to_string()), Some("# Untitled\n".to_string())),
                (Some("Untitled 2.md".to_string()), Some("# Untitled 2\n".to_string())),
            ],
            "two new documents in one folder",
        )
        .expect("the second takes the next free name, and each is titled with its own");
    }

    #[test]
    fn a_retitled_document_replaces_a_heading_title_and_keeps_every_byte_after_it() {
        let dir = scratch("retitle");
        let headed = dir.join("headed.md");
        let plain = dir.join("plain.md");
        std::fs::write(&headed, b"# Old\nbody\n\0archive").expect("the headed document is written");
        std::fs::write(&plain, b"a first line\nbody").expect("the plain document is written");
        retitle(&headed, "New").expect("the headed document is retitled");
        retitle(&plain, "New").expect("the plain document is retitled");
        let read = [&headed, &plain].map(|path| std::fs::read(path).ok());
        let _ = std::fs::remove_dir_all(&dir);
        is(read, [Some(b"# New\nbody\n\0archive".to_vec()), Some(b"# New\na first line\nbody".to_vec())], "a heading first line and a plain one")
            .expect("a heading is replaced, a plain first line keeps its place under the new title");
    }

    #[test]
    fn renaming_to_the_same_name_keeps_the_document_and_a_taken_name_is_refused() {
        let dir = scratch("rename");
        let note = dir.join("note.md");
        std::fs::write(&note, "# note\n").expect("the note is written");
        std::fs::write(dir.join("other.md"), "# other\n").expect("the other note is written");
        let same = rename(&note, "note", true).map_err(|e| e.kind());
        let taken = rename(&note, "other", true).map_err(|e| e.kind());
        let _ = std::fs::remove_dir_all(&dir);
        is((same, taken), (Ok(note.clone()), Err(std::io::ErrorKind::AlreadyExists)), "renaming to its own name, then to a taken one")
            .expect("its own name commits as no change, and another note's name is refused");
    }

    #[test]
    fn a_cached_modified_time_keeps_its_fraction_of_a_second() {
        let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_500);
        let item = BrowserItem {
            path: PathBuf::from("/notes/a.md"),
            name: "a".to_string(),
            kind: BrowserItemKind::File,
            modified,
            preview: String::new(),
            preview_lines: Vec::new(),
        };
        let restored = from_cached(&to_cached(&item)).modified;
        is(restored, modified, "a modified time half a second past a whole second, through the cache")
            .expect("the cache keeps the time to the nanosecond, so a note saved in the same second is still read again");

        let whole_second = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        is(restored, whole_second, "the same time against its whole second")
            .expect_err("the half second is kept, so the restored time is not the whole second");
    }
}
