use serde::{Serialize, Deserialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteMeta {
    pub uuid: String,
    pub title: String,
    pub path: String,
    pub modified: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateIndex {
    pub notes: HashMap<String, NoteMeta>,
}

impl Default for StateIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl StateIndex {
    pub fn new() -> Self {
        StateIndex {
            notes: HashMap::new(),
        }
    }

    pub fn load() -> io::Result<Self> {
        let path = state_path();
        if !path.exists() {
            return Ok(Self::new());
        }
        let data = fs::read_to_string(&path)?;
        serde_json::from_str(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    pub fn save(&self) -> io::Result<()> {
        let path = state_path();
        ensure_dir(path.parent().unwrap())?;
        let data = serde_json::to_string_pretty(self)?;
        fs::write(&path, data)
    }

    pub fn upsert(&mut self, meta: NoteMeta) {
        self.notes.insert(meta.uuid.clone(), meta);
    }

    pub fn remove(&mut self, uuid: &str) {
        self.notes.remove(uuid);
    }

    pub fn list(&self) -> Vec<&NoteMeta> {
        let mut notes: Vec<&NoteMeta> = self.notes.values().collect();
        notes.sort_by_key(|n| std::cmp::Reverse(n.modified));
        notes
    }
}

fn acord_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".acord")
}

pub fn cache_dir() -> PathBuf {
    acord_dir().join("cache")
}

fn state_path() -> PathBuf {
    acord_dir().join("state.json")
}

fn ensure_dir(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        fs::create_dir_all(dir)?;
    }
    Ok(())
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn title_from_text(text: &str) -> String {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() { continue; }
        let title = trimmed.trim_start_matches('#').trim();
        if !title.is_empty() {
            return title.chars().take(80).collect();
        }
    }
    "Untitled".into()
}

pub fn write_document(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::write(path, bytes)
}

pub fn load_from_file(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

pub fn cache_save(uuid: &str, text: &str) -> io::Result<PathBuf> {
    let dir = cache_dir();
    ensure_dir(&dir)?;

    let filename = format!("{}.sw", uuid);
    let path = dir.join(&filename);
    fs::write(&path, text)?;

    let mut index = StateIndex::load().unwrap_or_else(|_| StateIndex::new());
    index.upsert(NoteMeta {
        uuid: uuid.to_string(),
        title: title_from_text(text),
        path: path.to_string_lossy().into_owned(),
        modified: now_epoch(),
    });
    index.save()?;

    Ok(path)
}

pub fn cache_load(uuid: &str) -> io::Result<String> {
    let filename = format!("{}.sw", uuid);
    let path = cache_dir().join(filename);
    fs::read_to_string(path)
}

pub fn list_notes() -> Vec<NoteMeta> {
    StateIndex::load()
        .unwrap_or_else(|_| StateIndex::new())
        .list()
        .into_iter()
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RevisionKind {
    Auto,
    Save,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Revision {
    pub uuid: String,
    pub kind: RevisionKind,
    pub at: u64,
    pub title: String,
    pub path: String,
}

const AUTO_FILE: &str = "auto.md";
const SAVE_PREFIX: &str = "save-";

pub fn revisions_dir() -> PathBuf {
    acord_dir().join("revisions")
}

fn doc_dir(root: &Path, uuid: &str) -> PathBuf {
    root.join(uuid)
}

fn read_revision(path: &Path, uuid: &str, kind: RevisionKind, at: u64) -> Option<Revision> {
    let text = fs::read_to_string(path).ok()?;
    Some(Revision {
        uuid: uuid.to_string(),
        kind,
        at,
        title: title_from_text(&text),
        path: path.to_string_lossy().into_owned(),
    })
}

fn modified_epoch(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn save_revision_paths(root: &Path, uuid: &str) -> Vec<PathBuf> {
    let dir = doc_dir(root, uuid);
    let Ok(entries) = fs::read_dir(&dir) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(SAVE_PREFIX))
        })
        .collect();
    paths.sort();
    paths
}

fn record_autosave_in(root: &Path, uuid: &str, text: &str) -> io::Result<()> {
    let dir = doc_dir(root, uuid);
    ensure_dir(&dir)?;
    fs::write(dir.join(AUTO_FILE), text)
}

fn record_save_in(root: &Path, uuid: &str, text: &str) -> io::Result<bool> {
    let dir = doc_dir(root, uuid);
    ensure_dir(&dir)?;
    if let Some(newest) = save_revision_paths(root, uuid).last()
        && fs::read_to_string(newest).is_ok_and(|prev| prev == text)
    {
        return Ok(false);
    }
    let stamp = now_epoch();
    let mut path = dir.join(format!("{}{}.md", SAVE_PREFIX, stamp));
    let mut nth = 2;
    while path.exists() {
        path = dir.join(format!("{}{}-{}.md", SAVE_PREFIX, stamp, nth));
        nth += 1;
    }
    fs::write(&path, text)?;
    Ok(true)
}

fn revisions_in(root: &Path, uuid: &str) -> Vec<Revision> {
    let dir = doc_dir(root, uuid);
    let mut out: Vec<Revision> = save_revision_paths(root, uuid)
        .iter()
        .filter_map(|p| read_revision(p, uuid, RevisionKind::Save, modified_epoch(p)))
        .collect();
    let auto = dir.join(AUTO_FILE);
    if auto.exists()
        && let Some(rev) = read_revision(&auto, uuid, RevisionKind::Auto, modified_epoch(&auto))
    {
        out.push(rev);
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.at));
    out
}

fn unsaved_autosaves_in(root: &Path) -> Vec<Revision> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<Revision> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let uuid = e.file_name().to_string_lossy().into_owned();
            if !save_revision_paths(root, &uuid).is_empty() {
                return None;
            }
            let auto = e.path().join(AUTO_FILE);
            read_revision(&auto, &uuid, RevisionKind::Auto, modified_epoch(&auto))
        })
        .collect();
    out.sort_by_key(|r| std::cmp::Reverse(r.at));
    out
}

fn forget_document_in(root: &Path, uuid: &str) -> io::Result<()> {
    let dir = doc_dir(root, uuid);
    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

pub fn new_document_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn record_autosave(uuid: &str, text: &str) -> io::Result<()> {
    record_autosave_in(&revisions_dir(), uuid, text)
}

pub fn record_save(uuid: &str, text: &str) -> io::Result<bool> {
    record_save_in(&revisions_dir(), uuid, text)
}

pub fn revisions(uuid: &str) -> Vec<Revision> {
    revisions_in(&revisions_dir(), uuid)
}

pub fn unsaved_autosaves() -> Vec<Revision> {
    unsaved_autosaves_in(&revisions_dir())
}

pub fn forget_document(uuid: &str) -> io::Result<()> {
    forget_document_in(&revisions_dir(), uuid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    #[cfg(unix)]
    #[test]
    fn a_document_is_written_into_the_file_that_is_there() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root = temp_root("in-place");
        let doc = root.join("resume.html");
        fs::write(&doc, "before").expect("the document exists");
        fs::set_permissions(&doc, fs::Permissions::from_mode(0o640)).expect("its mode is set");
        let inode = fs::metadata(&doc).expect("the document's metadata").ino();

        write_document(&doc, b"after").expect("the document is written");
        let after = fs::metadata(&doc).expect("the document's metadata after the save");
        is(
            (after.ino(), after.mode() & 0o777, fs::read_to_string(&doc).ok()),
            (inode, 0o640, Some("after".to_string())),
            "the document after a save",
        )
        .expect("the save went into the same file, kept its mode, and the file holds the new text");

        fs::set_permissions(&doc, fs::Permissions::from_mode(0o440)).expect("the document is made read-only");
        is(
            write_document(&doc, b"refused").map_err(|e| e.to_string()),
            Err("Permission denied (os error 13)".to_string()),
            "a document its owner may not write",
        )
        .expect("the save is refused with the system's reason instead of replacing the file");
        is(fs::read_to_string(&doc).ok(), Some("after".to_string()), "the refused document")
            .expect("the refused document keeps the text it had");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn title_extraction() {
        assert_eq!(title_from_text("# My Note\nSome content"), "My Note");
        assert_eq!(title_from_text("Hello world"), "Hello world");
        assert_eq!(title_from_text(""), "Untitled");
        assert_eq!(title_from_text("\n\n## Section\nstuff"), "Section");
    }

    fn temp_root(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("acord-rev-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn one_autosave_slot_is_reused() {
        let root = temp_root("auto");
        record_autosave_in(&root, "doc", "first").unwrap();
        record_autosave_in(&root, "doc", "second").unwrap();
        let revs = revisions_in(&root, "doc");
        assert_eq!(revs.len(), 1);
        assert_eq!(revs[0].kind, RevisionKind::Auto);
        assert_eq!(fs::read_to_string(&revs[0].path).unwrap(), "second");
    }

    #[test]
    fn an_identical_manual_save_is_not_kept_twice() {
        let root = temp_root("dedup");
        assert!(record_save_in(&root, "doc", "same").unwrap());
        assert!(!record_save_in(&root, "doc", "same").unwrap());
        assert!(record_save_in(&root, "doc", "different").unwrap());
        let saves = save_revision_paths(&root, "doc");
        assert_eq!(saves.len(), 2);
    }

    #[test]
    fn an_autosave_survives_alongside_manual_saves() {
        let root = temp_root("both");
        record_save_in(&root, "doc", "saved").unwrap();
        record_autosave_in(&root, "doc", "unsaved edit").unwrap();
        let revs = revisions_in(&root, "doc");
        assert_eq!(revs.len(), 2);
        assert!(revs.iter().any(|r| r.kind == RevisionKind::Auto));
        assert!(revs.iter().any(|r| r.kind == RevisionKind::Save));
    }

    #[test]
    fn only_never_saved_documents_surface_as_recoverable() {
        let root = temp_root("recover");
        record_autosave_in(&root, "forgotten", "# Forgotten\nbody").unwrap();
        record_autosave_in(&root, "kept", "# Kept\nbody").unwrap();
        record_save_in(&root, "kept", "# Kept\nbody").unwrap();

        let loose = unsaved_autosaves_in(&root);
        assert_eq!(loose.len(), 1);
        assert_eq!(loose[0].uuid, "forgotten");
        assert_eq!(loose[0].title, "Forgotten");
    }

    #[test]
    fn forgetting_a_document_drops_its_revisions() {
        let root = temp_root("forget");
        record_autosave_in(&root, "doc", "body").unwrap();
        record_save_in(&root, "doc", "body").unwrap();
        forget_document_in(&root, "doc").unwrap();
        assert!(revisions_in(&root, "doc").is_empty());
    }

    #[test]
    fn state_index_round_trip() {
        let mut idx = StateIndex::new();
        idx.upsert(NoteMeta {
            uuid: "abc".into(),
            title: "Test".into(),
            path: "/tmp/test.sw".into(),
            modified: 1000,
        });
        assert_eq!(idx.list().len(), 1);
        idx.remove("abc");
        assert_eq!(idx.list().len(), 0);
    }
}
