use std::path::{Path, PathBuf};

pub const KEPT: usize = 12;

pub fn noted(recent: &[PathBuf], opened: &Path) -> Vec<PathBuf> {
    std::iter::once(opened.to_path_buf())
        .chain(recent.iter().filter(|kept| kept.as_path() != opened).cloned())
        .take(KEPT)
        .collect()
}

pub fn without(recent: &[PathBuf], gone: &Path) -> Vec<PathBuf> {
    recent.iter().filter(|kept| kept.as_path() != gone).cloned().collect()
}
