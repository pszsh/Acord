use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use acord_core::merge;

#[derive(Debug, Clone, PartialEq)]
struct DiskCopy {
    modified: f64,
    text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub base: String,
    pub disk: String,
}

#[derive(Debug, Default)]
pub struct DiskWatch {
    baseline: Option<DiskCopy>,
}

fn read(path: &Path, in_library: bool) -> Option<DiskCopy> {
    let bytes = std::fs::read(path).ok()?;
    let modified = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
    let text = match in_library {
        true => crate::sidecar::extract_from_md(&bytes).0,
        false => bytes,
    };
    Some(DiskCopy { modified, text: String::from_utf8_lossy(&text).into_owned() })
}

impl DiskWatch {
    pub fn record(&mut self, path: &Path, in_library: bool) {
        self.baseline = read(path, in_library);
    }

    pub fn forget(&mut self) {
        self.baseline = None;
    }

    pub fn conflict(&self, path: &Path, in_library: bool, open: &str) -> Option<Conflict> {
        let base = self.baseline.as_ref()?;
        let disk = read(path, in_library)?;
        merge::needs_merge(base.modified, &base.text, disk.modified, &disk.text, open)
            .then(|| Conflict { base: base.text.clone(), disk: disk.text })
    }
}

pub fn readable_text(bytes: Vec<u8>) -> Option<String> {
    String::from_utf8(bytes).ok().filter(|text| !text.contains('\0'))
}

pub fn keep_both(path: &Path) -> Result<PathBuf, String> {
    let acord = merge::sibling(path, merge::ACORD_TAG);
    let disk = merge::sibling(path, merge::DISK_TAG);
    for taken in [&acord, &disk] {
        if taken.exists() {
            let name = taken.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            return Err(format!("{name} already exists"));
        }
    }
    std::fs::rename(path, &disk).map_err(|e| e.to_string())?;
    Ok(acord)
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

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("acord-disk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        dir
    }

    #[test]
    fn a_file_opens_as_its_text_only_when_it_is_utf8_with_no_nul() {
        let utf16: Vec<u8> = "plan".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let latin1 = vec![b'c', b'a', b'f', 0xE9];
        let opened = [b"plan".to_vec(), utf16, latin1].map(readable_text);
        is(opened, [Some("plan".to_string()), None, None], "UTF-8 text, then UTF-16 text, then Latin-1 text")
            .expect("only UTF-8 with no NUL opens, so a write back never replaces bytes Acord could not read");
    }

    #[test]
    fn a_file_written_elsewhere_after_it_was_read_is_a_conflict() {
        let dir = scratch("watch");
        let file = dir.join("plan.md");
        std::fs::write(&file, "opened").expect("the file is written");
        let mut watch = DiskWatch::default();
        watch.record(&file, false);
        is(watch.conflict(&file, false, "edited in acord"), None, "nothing has touched the file since it was read")
            .expect("the file still holds what Acord read, so Acord's copy can be written");

        std::fs::write(&file, "edited outside").expect("the file is rewritten");
        is(
            watch.conflict(&file, false, "edited in acord"),
            Some(Conflict { base: "opened".to_string(), disk: "edited outside".to_string() }),
            "something else rewrote the file",
        )
        .expect("the outside change is caught, carrying what was read as the base and what is there now");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeping_both_moves_the_file_aside_and_refuses_when_a_name_is_taken() {
        let dir = scratch("both");
        let file = dir.join("plan.md");
        std::fs::write(&file, "on disk").expect("the file is written");
        is(keep_both(&file), Ok(dir.join("plan_acord.md")), "a file with both sibling names free")
            .expect("the name Acord's copy goes to is handed back");
        is(std::fs::read_to_string(dir.join("plan_fs.md")).ok(), Some("on disk".to_string()), "the file after keeping both")
            .expect("the disk's copy now lives under the disk's name, unchanged");

        std::fs::write(&file, "on disk again").expect("the file is written again");
        is(keep_both(&file), Err("plan_fs.md already exists".to_string()), "the disk's sibling name already taken")
            .expect("nothing is moved over an existing file; the reader is told which name is in the way");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
