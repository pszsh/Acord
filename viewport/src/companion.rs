use std::io;
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

const FOLDER: &str = ".external";
const LIBRARY: &str = "notes";
const SEPARATED: &str = ".separated";
const APPENDED: &[u8] = b"\n\x00ACORD-ARCHIVE\x00\n";
const COMMENT_OPEN: &str = "<!-- acord-archive";
const COMMENT_CLOSE: &str = "-->";
const ZIP: &[u8] = b"PK";

fn canonical(path: &Path) -> PathBuf {
    if let Ok(found) = std::fs::canonicalize(path) {
        return found;
    }
    match (path.parent().map(std::fs::canonicalize), path.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => path.to_path_buf(),
    }
}

fn inside(path: &Path, library: &Path) -> Option<PathBuf> {
    canonical(path).strip_prefix(canonical(library)).ok().map(Path::to_path_buf)
}

fn mirrored(path: &Path, library: &Path) -> Option<PathBuf> {
    inside(path, library).map(|within| library.join(FOLDER).join(LIBRARY).join(within))
}

fn flattened(document: &Path, library: &Path) -> PathBuf {
    let name: String = canonical(document)
        .to_string_lossy()
        .trim_start_matches(['/', '\\'])
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' => '.',
            _ => c,
        })
        .collect();
    library.join(FOLDER).join(format!("{name}.acord"))
}

pub fn of(document: &Path, library: &Path) -> PathBuf {
    match mirrored(document, library) {
        Some(mirror) => {
            let mut named = mirror.into_os_string();
            named.push(".acord");
            PathBuf::from(named)
        }
        None => flattened(document, library),
    }
}

pub fn read(document: &Path, library: &Path) -> Option<Vec<u8>> {
    std::fs::read(of(document, library)).ok().filter(|archive| !archive.is_empty())
}

fn removed(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn with_folder(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), std::fs::create_dir_all)
}

pub fn write(document: &Path, archive: Option<&[u8]>, library: &Path) -> io::Result<()> {
    let companion = of(document, library);
    match archive {
        Some(bytes) => {
            with_folder(&companion)?;
            std::fs::write(&companion, bytes)
        }
        None => removed(&companion),
    }
}

pub fn moved(from: &Path, to: &Path, library: &Path) -> io::Result<()> {
    if to.is_dir() {
        let (Some(held), Some(wanted)) = (mirrored(from, library), mirrored(to, library)) else { return Ok(()) };
        if !held.is_dir() {
            return Ok(());
        }
        with_folder(&wanted)?;
        return std::fs::rename(held, wanted);
    }
    let (held, wanted) = (of(from, library), of(to, library));
    if held == wanted {
        return Ok(());
    }
    if !held.exists() {
        return removed(&wanted);
    }
    with_folder(&wanted)?;
    std::fs::rename(held, wanted)
}

pub fn copied(from: &Path, to: &Path, library: &Path) -> io::Result<()> {
    write(to, read(from, library).as_deref(), library)
}

fn appended(note: &[u8]) -> Option<(usize, Vec<u8>)> {
    let at = note.windows(APPENDED.len()).rposition(|window| window == APPENDED)?;
    let archive = &note[at + APPENDED.len()..];
    archive.starts_with(ZIP).then(|| (at, archive.to_vec()))
}

fn commented(note: &[u8]) -> Option<(usize, Vec<u8>)> {
    let text = std::str::from_utf8(note).ok()?;
    let open = text.rfind(COMMENT_OPEN)?;
    let (payload, rest) = text[open + COMMENT_OPEN.len()..].split_once(COMMENT_CLOSE)?;
    let packed: String = payload.split_whitespace().collect();
    let archive = B64.decode(packed).ok()?;
    if !rest.trim().is_empty() || !archive.starts_with(ZIP) {
        return None;
    }
    let body = text[..open].trim_end().len();
    let newline = usize::from(text[body..open].starts_with('\n'));
    Some((body + newline, archive))
}

/// length of the text, and the zip after it
pub fn split(note: &[u8]) -> Option<(usize, Vec<u8>)> {
    match appended(note) {
        Some((end, archive)) => Some((commented(&note[..end]).map_or(end, |(earlier, _)| earlier), archive)),
        None => commented(note),
    }
}

fn separate_note(note: &Path, library: &Path) -> io::Result<()> {
    let Some((end, archive)) = split(&std::fs::read(note)?) else { return Ok(()) };
    let modified = filetime::FileTime::from_last_modification_time(&std::fs::metadata(note)?);
    write(note, Some(&archive), library)?;
    if read(note, library).as_deref() != Some(&archive[..]) {
        return Err(io::Error::other("its companion did not read back as it was written"));
    }
    let file = std::fs::OpenOptions::new().write(true).open(note)?;
    file.set_len(end as u64)?;
    drop(file);
    filetime::set_file_mtime(note, modified)
}

fn separate_other(file: &Path, library: &Path) -> io::Result<()> {
    let held = flattened(file, library);
    if !held.exists() {
        return Ok(());
    }
    let wanted = of(file, library);
    with_folder(&wanted)?;
    std::fs::rename(held, wanted)
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdown"))
}

fn separate_folder(folder: &Path, library: &Path, refused: &mut Vec<String>) {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) => return refused.push(format!("{}: {e}", folder.display())),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            separate_folder(&path, library, refused);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let separated = match is_markdown(&path) {
            true => separate_note(&path, library),
            false => separate_other(&path, library),
        };
        if let Err(e) = separated {
            refused.push(format!("{}: {e}", path.display()));
        }
    }
}

/// repeats on each start until one full pass succeeds
pub fn separate(library: &Path) -> Result<(), String> {
    let done = library.join(FOLDER).join(LIBRARY).join(SEPARATED);
    if !library.is_dir() || done.exists() {
        return Ok(());
    }
    let mut refused = Vec::new();
    separate_folder(library, library, &mut refused);
    if !refused.is_empty() {
        return Err(refused.join("\n"));
    }
    with_folder(&done).and_then(|()| std::fs::write(&done, "")).map_err(|e| format!("{}: {e}", done.display()))
}
