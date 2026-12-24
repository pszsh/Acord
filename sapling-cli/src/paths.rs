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
                break;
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

pub fn metadata(root: &Path) -> Result<serde_json::Value, String> {
    cargo_metadata(root, &["--no-deps"])
}

fn cargo_metadata(root: &Path, narrowed: &[&str]) -> Result<serde_json::Value, String> {
    let root = std::path::absolute(root).map_err(|e| format!("{} has no absolute path: {e}", root.display()))?;
    let manifest = root.join("Cargo.toml");
    let ran = std::process::Command::new("cargo")
        .arg("metadata")
        .args(narrowed)
        .args(["--format-version", "1", "--manifest-path"])
        .arg(&manifest)
        .current_dir(&root)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .output()
        .map_err(|e| format!("cargo metadata could not start: {e}"))?;
    if !ran.status.success() {
        return Err(format!("cargo metadata refused {}: {}", manifest.display(), String::from_utf8_lossy(&ran.stderr).trim()));
    }
    serde_json::from_slice(&ran.stdout).map_err(|e| format!("cargo metadata printed something that is not JSON: {e}"))
}

pub const CONFIG: &str = "config.toml";
pub const KEPT_IN_THE_STAGE: &str = ".sapling";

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

pub fn package_name(root: &Path) -> Result<String, String> {
    let manifest = root.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("{}: {e}", manifest.display()))?;
    doc.get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("{} names no package", manifest.display()))
}

pub fn module_of(root: &Path, source: &str) -> Option<String> {
    let rest = Path::new(source).strip_prefix(root.join("src")).ok()?;
    let mut parts: Vec<String> = rest
        .parent()
        .into_iter()
        .flat_map(|p| p.components())
        .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
        .collect();
    let stem = rest.file_stem()?.to_str()?;
    if !matches!(stem, "lib" | "main" | "mod") {
        parts.push(stem.to_string());
    }
    Some(parts.join("::"))
}
