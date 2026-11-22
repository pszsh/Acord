use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GitMark {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

impl GitMark {
    pub fn letter(self) -> &'static str {
        match self {
            GitMark::Modified => "M",
            GitMark::Added => "A",
            GitMark::Deleted => "D",
            GitMark::Renamed => "R",
            GitMark::Untracked => "U",
            GitMark::Conflicted => "!",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineChange {
    Gone,
    Came,
}

pub type LineChanges = Vec<(usize, LineChange)>;

pub fn changed_lines(original: &str, current: &str) -> (LineChanges, LineChanges) {
    let (mut gone, mut came) = (Vec::new(), Vec::new());
    let (mut left, mut right) = (0, 0);
    for row in acord_core::merge::rows(original, current) {
        let differs = row.differs();
        if row.acord.is_some() {
            if differs {
                gone.push((left, LineChange::Gone));
            }
            left += 1;
        }
        if row.disk.is_some() {
            if differs {
                came.push((right, LineChange::Came));
            }
            right += 1;
        }
    }
    (gone, came)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Original {
    Absent,
    Kept(Vec<u8>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marks {
    pub git: BTreeMap<PathBuf, GitMark>,
    pub saved: BTreeSet<PathBuf>,
    pub unsaved: BTreeSet<PathBuf>,
}

impl Marks {
    pub fn is_empty(&self) -> bool {
        self.git.is_empty() && self.saved.is_empty() && self.unsaved.is_empty()
    }

    pub fn changed(&self, path: &Path) -> bool {
        self.git.contains_key(path) || self.saved.contains(path) || self.unsaved.contains(path)
    }

    pub fn holds_change(&self, folder: &Path) -> bool {
        let under = |path: &PathBuf| path.starts_with(folder) && path != folder;
        self.git.keys().any(under) || self.saved.iter().any(under) || self.unsaved.iter().any(under)
    }
}

#[derive(Clone)]
pub struct Workspace {
    root: PathBuf,
    store: PathBuf,
    top: Option<PathBuf>,
}

fn stamp(root: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in root.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

pub fn store_for(stores: &Path, root: &Path) -> PathBuf {
    stores.join(stamp(root))
}

fn git(dir: &Path, args: &[&str]) -> io::Result<Option<Vec<u8>>> {
    let output = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    Ok(output.status.success().then_some(output.stdout))
}

fn top_level(root: &Path) -> io::Result<Option<PathBuf>> {
    let Some(out) = git(root, &["rev-parse", "--show-toplevel"])? else { return Ok(None) };
    let line = String::from_utf8_lossy(&out).trim_end().to_string();
    Ok(Some(fs::canonicalize(line)?))
}

pub fn parse_status(top: &Path, porcelain: &[u8]) -> BTreeMap<PathBuf, GitMark> {
    let mut marks = BTreeMap::new();
    let mut fields = porcelain.split(|b| *b == 0).filter(|f| f.len() > 3);
    while let Some(field) = fields.next() {
        let (x, y) = (field[0], field[1]);
        let path = top.join(String::from_utf8_lossy(&field[3..]).as_ref());
        let mark = match (x, y) {
            (b'?', b'?') => GitMark::Untracked,
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => GitMark::Conflicted,
            (b'R', _) | (_, b'R') => GitMark::Renamed,
            (b'A', _) => GitMark::Added,
            (b'D', _) | (_, b'D') => GitMark::Deleted,
            _ => GitMark::Modified,
        };
        if x == b'R' || x == b'C' {
            fields.next();
        }
        marks.insert(path, mark);
    }
    marks
}

impl Workspace {
    pub fn open(root: &Path, stores: &Path) -> io::Result<Workspace> {
        let root = fs::canonicalize(root)?;
        if !root.is_dir() {
            return Err(io::Error::new(io::ErrorKind::NotADirectory, format!("{} is not a folder", root.display())));
        }
        let store = store_for(stores, &root);
        fs::create_dir_all(&store)?;
        let top = top_level(&root)?;
        Ok(Workspace { root, store, top })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn in_git(&self) -> bool {
        self.top.is_some()
    }

    pub fn holds(&self, path: &Path) -> bool {
        path.starts_with(&self.root)
    }

    fn relative<'a>(&self, path: &'a Path) -> io::Result<&'a Path> {
        path.strip_prefix(&self.root)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("{} is outside {}", path.display(), self.root.display())))
    }

    fn kept_at(&self, relative: &Path) -> PathBuf {
        self.store.join("files").join(relative)
    }

    fn absent_at(&self, relative: &Path) -> PathBuf {
        self.store.join("absent").join(relative)
    }

    pub fn remember(&self, path: &Path) -> io::Result<()> {
        let relative = self.relative(path)?;
        let (kept, absent) = (self.kept_at(relative), self.absent_at(relative));
        if kept.exists() || absent.exists() {
            return Ok(());
        }
        let (into, bytes) = match fs::read(path) {
            Ok(bytes) => (kept, bytes),
            Err(why) if why.kind() == io::ErrorKind::NotFound => (absent, Vec::new()),
            Err(why) => return Err(why),
        };
        fs::create_dir_all(into.parent().expect("a kept file sits in the store"))?;
        fs::write(into, bytes)
    }

    pub fn original(&self, path: &Path) -> io::Result<Option<Original>> {
        let relative = self.relative(path)?;
        if self.absent_at(relative).exists() {
            return Ok(Some(Original::Absent));
        }
        match fs::read(self.kept_at(relative)) {
            Ok(bytes) => Ok(Some(Original::Kept(bytes))),
            Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(why) => Err(why),
        }
    }

    fn remembered(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for dir in [self.store.join("files"), self.store.join("absent")] {
            walk(&dir, &mut |file| {
                if let Ok(relative) = file.strip_prefix(&dir) {
                    found.push(self.root.join(relative));
                }
            });
        }
        found
    }

    pub fn saved_since_opened(&self) -> io::Result<BTreeSet<PathBuf>> {
        let mut saved = BTreeSet::new();
        for path in self.remembered() {
            let now = match fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(why) if why.kind() == io::ErrorKind::NotFound => None,
                Err(why) => return Err(why),
            };
            let differs = match (self.original(&path)?, now) {
                (Some(Original::Kept(then)), Some(now)) => then != now,
                (Some(Original::Absent), None) => false,
                _ => true,
            };
            if differs {
                saved.insert(path);
            }
        }
        Ok(saved)
    }

    pub fn revert(&self, path: &Path) -> io::Result<()> {
        match self.original(path)? {
            Some(Original::Kept(bytes)) => fs::write(path, bytes),
            Some(Original::Absent) => match fs::remove_file(path) {
                Err(why) if why.kind() == io::ErrorKind::NotFound => Ok(()),
                gone => gone,
            },
            None => Err(io::Error::new(io::ErrorKind::NotFound, format!("Acord kept no original of {}", path.display()))),
        }
    }

    pub fn git_marks(&self) -> io::Result<BTreeMap<PathBuf, GitMark>> {
        let Some(top) = &self.top else { return Ok(BTreeMap::new()) };
        let out = git(&self.root, &["status", "--porcelain=v1", "-z", "-u"])?
            .ok_or_else(|| io::Error::other(format!("git status failed in {}", self.root.display())))?;
        Ok(parse_status(top, &out).into_iter().filter(|(path, _)| self.holds(path)).collect())
    }

    pub fn close(self) -> io::Result<()> {
        fs::remove_dir_all(&self.store)
    }
}

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted {
        return Ok(());
    }
    Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
}

fn walk(dir: &Path, found: &mut dyn FnMut(&Path)) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        match path.is_dir() {
            true => walk(&path, found),
            false => found(&path),
        }
    }
}

struct Plot(PathBuf);

impl Drop for Plot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn plot(name: &str) -> Plot {
    let at = std::env::temp_dir().join(format!("acord-workspace-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&at);
    fs::create_dir_all(at.join("root/notes")).expect("the test folders are made");
    Plot(fs::canonicalize(at).expect("the test folder resolves"))
}

fn saved_after(name: &str, written: &[u8]) -> Result<Vec<String>, String> {
    let plot = plot(name);
    let root = plot.0.join("root");
    let file = root.join("notes/a.md");
    fs::write(&file, b"one").map_err(|why| why.to_string())?;
    let workspace = Workspace::open(&root, &plot.0.join("stores")).map_err(|why| why.to_string())?;
    workspace.remember(&file).map_err(|why| why.to_string())?;
    fs::write(&file, b"two").map_err(|why| why.to_string())?;
    workspace.remember(&file).map_err(|why| why.to_string())?;
    fs::write(&file, written).map_err(|why| why.to_string())?;
    let saved = workspace.saved_since_opened().map_err(|why| why.to_string())?;
    Ok(saved.iter().map(|path| path.strip_prefix(&root).expect("under the root").display().to_string()).collect())
}

#[sapling::seed(saved_since_opened)]
fn a_file_saved_twice_is_changed_against_the_text_it_had_when_first_remembered() -> Result<(), String> {
    is(saved_after("twice", b"two"), Ok(vec!["notes/a.md".to_string()]), "a.md remembered as one, saved as two, remembered again, still two")
}

#[sapling::breaks(a_file_saved_twice_is_changed_against_the_text_it_had_when_first_remembered)]
fn a_file_saved_back_to_its_first_text_is_not_changed() -> Result<(), String> {
    is(saved_after("back", b"one"), Ok(vec!["notes/a.md".to_string()]), "a.md remembered as one, saved as two, remembered again, then one")
}

fn reverted(name: &str, remembered: bool) -> Result<String, String> {
    let plot = plot(name);
    let root = plot.0.join("root");
    let file = root.join("notes/a.md");
    fs::write(&file, b"one").map_err(|why| why.to_string())?;
    let workspace = Workspace::open(&root, &plot.0.join("stores")).map_err(|why| why.to_string())?;
    if remembered {
        workspace.remember(&file).map_err(|why| why.to_string())?;
    }
    fs::write(&file, b"two").map_err(|why| why.to_string())?;
    workspace.revert(&file).map_err(|why| why.to_string())?;
    fs::read_to_string(&file).map_err(|why| why.to_string())
}

#[sapling::seed(revert)]
fn reverting_a_remembered_file_writes_its_original_back() -> Result<(), String> {
    is(reverted("revert", true), Ok("one".to_string()), "a.md remembered as one, saved as two, then reverted")
}

#[sapling::breaks(reverting_a_remembered_file_writes_its_original_back)]
fn a_file_never_remembered_has_no_original_to_revert_to() -> Result<(), String> {
    is(reverted("unremembered", false), Ok("one".to_string()), "a.md never remembered, saved as two, then reverted")
}

fn statuses(porcelain: &[u8]) -> Vec<(String, GitMark)> {
    parse_status(Path::new("/top"), porcelain).into_iter().map(|(path, mark)| (path.display().to_string(), mark)).collect()
}

#[sapling::seed(parse_status)]
fn a_rename_marks_its_new_path_and_drops_the_old_one() -> Result<(), String> {
    is(
        statuses(b" M src/a.rs\0R  b.md\0old.md\0?? new.txt\0"),
        vec![("/top/b.md".to_string(), GitMark::Renamed), ("/top/new.txt".to_string(), GitMark::Untracked), ("/top/src/a.rs".to_string(), GitMark::Modified)],
        "a modified file, a rename from old.md to b.md, and an untracked file",
    )
}

#[sapling::breaks(a_rename_marks_its_new_path_and_drops_the_old_one)]
fn a_copy_without_its_origin_field_reads_the_next_entry_as_its_origin() -> Result<(), String> {
    is(
        statuses(b" M src/a.rs\0R  b.md\0?? new.txt\0"),
        vec![("/top/b.md".to_string(), GitMark::Renamed), ("/top/new.txt".to_string(), GitMark::Untracked), ("/top/src/a.rs".to_string(), GitMark::Modified)],
        "a rename whose origin field is missing",
    )
}

fn changed_numbers(original: &str, current: &str) -> (Vec<usize>, Vec<usize>) {
    let (gone, came) = changed_lines(original, current);
    (gone.into_iter().map(|(line, _)| line).collect(), came.into_iter().map(|(line, _)| line).collect())
}

#[sapling::seed(changed_lines)]
fn an_edited_line_is_marked_on_both_sides_and_an_inserted_one_only_on_the_new_side() -> Result<(), String> {
    is(changed_numbers("a\nb\nc\n", "a\nB\nnew\nc\n"), (vec![1], vec![1, 2]), "b edited to B and a line inserted after it")
}

#[sapling::breaks(an_edited_line_is_marked_on_both_sides_and_an_inserted_one_only_on_the_new_side)]
fn lines_shifted_by_an_insertion_above_are_not_marked() -> Result<(), String> {
    is(changed_numbers("a\nb\nc\n", "new\na\nb\nc\n"), (vec![1], vec![1, 2]), "a line inserted at the top")
}
