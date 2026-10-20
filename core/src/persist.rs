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

pub fn acord_dir() -> PathBuf {
    std::env::home_dir().expect("the user has a home directory for ~/.acord").join(".acord")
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

pub fn title_of(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim().trim_start_matches('#').trim()
}

pub fn retitled(document: &[u8], title: &str) -> Vec<u8> {
    let mut titled = format!("# {}", title.trim()).into_bytes();
    if document.first() == Some(&b'#') {
        let first_line_end = document.iter().position(|&b| b == b'\n').unwrap_or(document.len());
        titled.extend_from_slice(&document[first_line_end..]);
    } else {
        titled.push(b'\n');
        titled.extend_from_slice(document);
    }
    titled
}

pub fn adopt_title(open: &str, disk: &str) -> Option<String> {
    let title = title_of(disk);
    if title_of(open) == title {
        return None;
    }
    String::from_utf8(retitled(open.as_bytes(), title)).ok()
}

pub fn file_stem_for(title: &str) -> Option<String> {
    let kept: String = title
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    let visible = kept.trim_start_matches(|c: char| c == '.' || c.is_whitespace());
    let stem: String = visible.chars().take(60).collect();
    let stem = stem.trim_end();
    (!stem.is_empty()).then(|| stem.to_string())
}

fn free_document_path(folder: &Path, stem: &str, ext: &str, current: Option<&Path>) -> PathBuf {
    let mut n = 1usize;
    loop {
        let name = match n {
            1 => format!("{stem}.{ext}"),
            n => format!("{stem} {n}.{ext}"),
        };
        let candidate = folder.join(name);
        let is_current = current.is_some_and(|c| same_file::is_same_file(c, &candidate).is_ok_and(|same| same));
        if is_current || !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

pub fn new_document_path(folder: &Path, text: &str) -> PathBuf {
    let stem = file_stem_for(title_of(text)).unwrap_or_else(|| "Untitled".to_string());
    free_document_path(folder, &stem, "md", None)
}

pub fn follow_title(document: &Path, title: &str) -> io::Result<PathBuf> {
    let Some(stem) = file_stem_for(title) else { return Ok(document.to_path_buf()) };
    let invalid = |why: &str| io::Error::new(io::ErrorKind::InvalidInput, why.to_string());
    let folder = document.parent().ok_or_else(|| invalid("the document has no folder"))?;
    let ext = document.extension().and_then(|e| e.to_str()).ok_or_else(|| invalid("the document has no extension"))?;
    let dest = free_document_path(folder, &stem, ext, Some(document));
    if dest != document && document.exists() {
        fs::rename(document, &dest)?;
    }
    Ok(dest)
}

pub fn load_from_file(path: &Path) -> io::Result<String> {
    fs::read_to_string(path)
}

pub fn cache_save(uuid: &str, text: &str) -> io::Result<PathBuf> {
    let dir = cache_dir();
    ensure_dir(&dir)?;

    let filename = format!("{}.sw", document_id(uuid)?);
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
    let filename = format!("{}.sw", document_id(uuid)?);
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

fn document_id(uuid: &str) -> io::Result<&str> {
    match uuid::Uuid::parse_str(uuid) {
        Ok(id) if id.hyphenated().to_string() == uuid => Ok(uuid),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, format!("'{uuid}' is not a document id"))),
    }
}

fn doc_dir(root: &Path, uuid: &str) -> io::Result<PathBuf> {
    Ok(root.join(document_id(uuid)?))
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
    let Ok(dir) = doc_dir(root, uuid) else { return Vec::new() };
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
    let dir = doc_dir(root, uuid)?;
    ensure_dir(&dir)?;
    fs::write(dir.join(AUTO_FILE), text)
}

fn record_save_in(root: &Path, uuid: &str, text: &str) -> io::Result<bool> {
    let dir = doc_dir(root, uuid)?;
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
    let Ok(dir) = doc_dir(root, uuid) else { return Vec::new() };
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
            if document_id(&uuid).is_err() || !save_revision_paths(root, &uuid).is_empty() {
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
    let dir = doc_dir(root, uuid)?;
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

    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .expect("the folder is listed")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_document_follows_its_title_to_a_free_name_and_stays_put_once_there() {
        let root = temp_root("follow");
        let old = root.join("Old.md");
        fs::write(&old, "# Taken\nmine").expect("the document is written");
        fs::write(root.join("Taken.md"), "# Taken\ntheirs").expect("the other document is written");
        let moved = follow_title(&old, "Taken").expect("the document follows its title");
        let again = follow_title(&moved, "Taken").expect("the document follows the same title again");
        let found = (
            moved.file_name().map(|n| n.to_string_lossy().into_owned()),
            again == moved,
            names_in(&root),
            fs::read_to_string(root.join("Taken.md")).ok(),
        );
        let _ = fs::remove_dir_all(&root);
        is(
            found,
            (
                Some("Taken 2.md".to_string()),
                true,
                vec!["Taken 2.md".to_string(), "Taken.md".to_string()],
                Some("# Taken\ntheirs".to_string()),
            ),
            "a document retitled to a name another document holds, then saved again",
        )
        .expect("it takes the next free name, leaves the other document alone, and does not move again");
    }

    #[test]
    fn a_title_names_a_file_in_the_documents_own_folder_and_an_unnameable_one_moves_nothing() {
        let root = temp_root("separators");
        let doc = root.join("note.md");
        fs::write(&doc, "# a/b: c").expect("the document is written");
        let named = follow_title(&doc, "a/b: c").expect("the document follows a title with separators");
        let unnameable = follow_title(&named, "/:?").expect("the document follows a title of separators only");
        let found = (named == root.join("ab c.md"), unnameable == named, names_in(&root));
        let _ = fs::remove_dir_all(&root);
        is(found, (true, true, vec!["ab c.md".to_string()]), "a title with separators, then one of nothing else")
            .expect("separators are dropped from the name, and a title with nothing left keeps the name it has");
    }

    #[test]
    fn a_title_that_only_changes_case_renames_the_document_itself() {
        let root = temp_root("case");
        let doc = root.join("foo.md");
        fs::write(&doc, "# Foo").expect("the document is written");
        let moved = follow_title(&doc, "Foo").expect("the document follows its title");
        let found = (moved == root.join("Foo.md"), names_in(&root));
        let _ = fs::remove_dir_all(&root);
        is(found, (true, vec!["Foo.md".to_string()]), "a lowercase name given a capitalized title")
            .expect("the one document takes the new case, even where the system ignores case");
    }

    #[test]
    fn a_new_document_is_named_by_its_title_or_untitled_and_never_takes_a_name_in_use() {
        let root = temp_root("new-path");
        fs::write(root.join("Plans.md"), "# Plans").expect("the existing document is written");
        let found = [new_document_path(&root, "# Plans\nmore"), new_document_path(&root, "# \n"), new_document_path(&root, "## Ideas")];
        let _ = fs::remove_dir_all(&root);
        is(found, [root.join("Plans 2.md"), root.join("Untitled.md"), root.join("Ideas.md")], "three new documents")
            .expect("a title in use gets the next number, no title is Untitled, and a free title is the name");
    }

    #[test]
    fn an_open_document_adopts_a_title_changed_on_disk_and_keeps_its_own_lines() {
        is(adopt_title("# Old\nmy edits", "# New\nbody"), Some("# New\nmy edits".to_string()), "a document retitled on disk")
            .expect("the open document takes the new title and keeps the lines it has");
        is(adopt_title("Groceries\nmilk", "Groceries\nmilk"), None, "a document moved with its title unchanged")
            .expect("a title that did not change leaves the open document alone, even when it is not a heading");
    }

    #[test]
    fn one_autosave_slot_is_reused() {
        let root = temp_root("auto");
        let doc = new_document_id();
        record_autosave_in(&root, &doc, "first").unwrap();
        record_autosave_in(&root, &doc, "second").unwrap();
        let revs = revisions_in(&root, &doc);
        assert_eq!(revs.len(), 1);
        assert_eq!(revs[0].kind, RevisionKind::Auto);
        assert_eq!(fs::read_to_string(&revs[0].path).unwrap(), "second");
    }

    #[test]
    fn an_identical_manual_save_is_not_kept_twice() {
        let root = temp_root("dedup");
        let doc = new_document_id();
        assert!(record_save_in(&root, &doc, "same").unwrap());
        assert!(!record_save_in(&root, &doc, "same").unwrap());
        assert!(record_save_in(&root, &doc, "different").unwrap());
        let saves = save_revision_paths(&root, &doc);
        assert_eq!(saves.len(), 2);
    }

    #[test]
    fn an_autosave_survives_alongside_manual_saves() {
        let root = temp_root("both");
        let doc = new_document_id();
        record_save_in(&root, &doc, "saved").unwrap();
        record_autosave_in(&root, &doc, "unsaved edit").unwrap();
        let revs = revisions_in(&root, &doc);
        assert_eq!(revs.len(), 2);
        assert!(revs.iter().any(|r| r.kind == RevisionKind::Auto));
        assert!(revs.iter().any(|r| r.kind == RevisionKind::Save));
    }

    #[test]
    fn only_never_saved_documents_surface_as_recoverable() {
        let root = temp_root("recover");
        let (forgotten, kept) = (new_document_id(), new_document_id());
        record_autosave_in(&root, &forgotten, "# Forgotten\nbody").unwrap();
        record_autosave_in(&root, &kept, "# Kept\nbody").unwrap();
        record_save_in(&root, &kept, "# Kept\nbody").unwrap();

        let loose = unsaved_autosaves_in(&root);
        assert_eq!(loose.len(), 1);
        assert_eq!(loose[0].uuid, forgotten);
        assert_eq!(loose[0].title, "Forgotten");
    }

    #[test]
    fn forgetting_a_document_drops_its_revisions() {
        let root = temp_root("forget");
        let doc = new_document_id();
        record_autosave_in(&root, &doc, "body").unwrap();
        record_save_in(&root, &doc, "body").unwrap();
        forget_document_in(&root, &doc).unwrap();
        assert!(revisions_in(&root, &doc).is_empty());
    }

    #[test]
    fn only_a_document_id_names_a_revision_folder_and_anything_else_is_refused_untouched() {
        let root = temp_root("ids").join("revisions");
        fs::create_dir_all(&root).unwrap();
        let id = new_document_id();
        record_autosave_in(&root, &id, "body").unwrap();
        let names = ["..", "../revisions", "DOC"];
        let refused = names.map(|name| forget_document_in(&root, name).map_err(|e| e.to_string()));
        assert_eq!(refused, names.map(|name| Err(format!("'{name}' is not a document id"))));
        assert_eq!(revisions_in(&root, &id).len(), 1);
        forget_document_in(&root, &id).unwrap();
        assert_eq!(revisions_in(&root, &id).len(), 0);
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
