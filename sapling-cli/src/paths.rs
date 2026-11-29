use std::path::{Path, PathBuf};

pub const STAGE: &str = ".sapling";

pub fn project_root(from: &Path) -> Result<PathBuf, String> {
    let mut nearest: Option<PathBuf> = None;
    let mut workspace: Option<PathBuf> = None;
    let mut at = Some(from);
    while let Some(dir) = at {
        let manifest = dir.join("Cargo.toml");
        if let Ok(text) = std::fs::read_to_string(&manifest) {
            if nearest.is_none() {
                nearest = Some(dir.to_path_buf());
            }
            if declares_workspace(&text) {
                workspace = Some(dir.to_path_buf());
            }
        }
        at = dir.parent();
    }
    workspace
        .or(nearest)
        .ok_or_else(|| format!("{} sits under no Cargo.toml", from.display()))
}

fn declares_workspace(manifest: &str) -> bool {
    manifest
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").replace(' ', ""))
        .any(|l| l == "[workspace]")
}

pub fn crate_root(from: &Path) -> Result<PathBuf, String> {
    let mut at = if from.is_dir() { Some(from) } else { from.parent() };
    while let Some(dir) = at {
        if let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml"))
            && declares_package(&text)
        {
            return Ok(dir.to_path_buf());
        }
        at = dir.parent();
    }
    Err(format!("{} sits in no crate of its own", from.display()))
}

fn declares_package(manifest: &str) -> bool {
    manifest
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").replace(' ', ""))
        .any(|l| l == "[package]")
}

pub fn stage_dir(from: &Path) -> Result<PathBuf, String> {
    Ok(project_root(from)?.join(STAGE))
}

pub fn cache_dir(from: &Path) -> Result<PathBuf, String> {
    let target = match std::env::var("CARGO_TARGET_DIR") {
        Ok(dir) if !dir.trim().is_empty() => PathBuf::from(dir.trim()),
        _ => project_root(from)?.join("target"),
    };
    Ok(target.join(STAGE))
}

pub const CONFIG: &str = "config.toml";
pub const KEPT_IN_THE_STAGE: &str = ".sapling";
pub const KEPT_BESIDE: &str = "beside";

pub fn tests_for(root: &Path, source: &Path) -> PathBuf {
    let beside = source.with_extension(crate::test_file::EXTENSION);
    let staged = source.strip_prefix(root).ok().map(|rest| root.join(STAGE).join(rest).with_extension(crate::test_file::EXTENSION));
    if beside.is_file() {
        return beside;
    }
    match staged {
        Some(staged) if staged.is_file() || kept_in_the_stage(root, source) => staged,
        _ => beside,
    }
}

fn kept_in_the_stage(root: &Path, source: &Path) -> bool {
    let layers = crate_root(source).ok().into_iter().chain(std::iter::once(root.to_path_buf()));
    for layer in layers {
        let Ok(text) = std::fs::read_to_string(layer.join(STAGE).join(CONFIG)) else { continue };
        let Ok(config) = text.parse::<toml_edit::DocumentMut>() else { continue };
        if let Some(kept) = config.get("tests").and_then(|t| t.as_str()) {
            return kept == KEPT_IN_THE_STAGE;
        }
    }
    false
}
