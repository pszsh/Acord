use std::path::{Path, PathBuf};

use crate::paths;
use crate::surface::{Item, Surface};

pub struct Stage {
    pub dir: PathBuf,
    pub root: PathBuf,
}

impl Stage {
    pub fn open(from: &Path) -> Result<Stage, String> {
        let root = paths::project_root(from)?;
        let dir = paths::stage_dir(from)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Stage { dir, root })
    }
}

pub fn candidates<'a>(surface: &'a Surface, path: &str) -> Vec<&'a Item> {
    let asked: Vec<&str> =
        path.split("::").map(str::trim).filter(|s| !s.is_empty() && *s != "crate").collect();
    let Some((name, above)) = asked.split_last() else {
        return Vec::new();
    };
    surface
        .items
        .iter()
        .filter(|i| i.name == *name)
        .filter(|i| above.iter().all(|seg| owns(i, seg)))
        .collect()
}

pub fn resolve<'a>(surface: &'a Surface, path: &str) -> Result<&'a Item, String> {
    if path.split("::").all(|s| s.trim().is_empty() || s.trim() == "crate") {
        return Err("name a function, such as `surface::Surface::scan`".to_string());
    }
    match candidates(surface, path).as_slice() {
        [] => Err(crate::codes::refused(
            crate::codes::Code::NoSuchFunction,
            &format!("`{path}` names no function this project implements."),
            &[],
        )),
        [one] => Ok(one),
        many => Err(crate::codes::refused(
            crate::codes::Code::AmbiguousSeed,
            &format!("`{path}` names {} functions. Say which:", many.len()),
            &many.iter().map(|i| format!("    {}", qualified(i))).collect::<Vec<_>>(),
        )),
    }
}

fn owns(item: &Item, segment: &str) -> bool {
    if item.owner.as_deref() == Some(segment) {
        return true;
    }
    let file = format!("{segment}.rs");
    Path::new(&item.module)
        .components()
        .any(|c| c.as_os_str().to_str().is_some_and(|s| s == segment || s == file))
}

pub fn qualified(item: &Item) -> String {
    let stem = Path::new(&item.module).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    match &item.owner {
        Some(owner) => format!("{stem}::{owner}::{}", item.name),
        None => format!("{stem}::{}", item.name),
    }
}

pub fn seeded_as(item: &Item) -> String {
    match &item.owner {
        Some(owner) => format!("{}::{}", owner.split('<').next().unwrap_or(owner).trim(), item.name),
        None => item.name.clone(),
    }
}
