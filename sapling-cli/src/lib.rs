pub mod cli;
pub mod adoption;
pub mod building;
pub mod codes;
pub mod connecting;
pub mod hook;
pub mod growing;
pub mod ignore;
pub mod manifest;
pub mod marks;
pub mod native;
pub mod ordinary;
pub mod paths;
pub mod prepare;
pub mod reach;
pub mod structure;
pub mod run;
pub mod sandbox;
pub mod score;
pub mod seeding;
pub mod session;
pub mod stage;
pub mod surface;
pub mod test_file;

#[cfg(test)]
mod tests;

pub use structure::{Check, GrowthId, Kind, NodeId, Tests};
pub use run::{render, Report, Verdict};
pub use surface::{CallSite, Item, Surface, Visibility};

use std::path::{Path, PathBuf};

pub struct SourceFile {
    pub module: String,
    pub text: String,
    pub publishable: bool,
}

const NOT_OURS: &[&str] = &[
    "target", "build", "external", "third_party", "vendor", "node_modules", "dist", "Packed",
    "libraries", "examples", "tests", "benches",
];

pub fn read_rust_files(roots: &[&str]) -> Result<Vec<SourceFile>, String> {
    let mut out = Vec::new();
    for root in roots {
        let dir = Path::new(root);
        let publishable = publishable_at(dir).unwrap_or(true);
        let members = plot_members(dir)?;
        collect(dir, members.as_deref(), publishable, &mut out)?;
    }
    out.sort_by(|a, b| a.module.cmp(&b.module));
    Ok(out)
}

fn publishable_at(dir: &Path) -> Option<bool> {
    let manifest = dir.join("Cargo.toml");
    let text = std::fs::read_to_string(manifest).ok()?;
    let declared = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").replace(' ', ""))
        .any(|l| l.starts_with("publish=false"));
    Some(!declared)
}

pub fn plot_members(root: &Path) -> Result<Option<Vec<PathBuf>>, String> {
    let manifest = root.join("Cargo.toml");
    if !manifest.is_file() {
        return Ok(None);
    }
    let ran = std::process::Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1", "--manifest-path"])
        .arg(&manifest)
        .output()
        .map_err(|e| format!("cargo metadata could not start: {e}"))?;
    if !ran.status.success() {
        return Err(format!("cargo metadata refused {}: {}", manifest.display(), String::from_utf8_lossy(&ran.stderr).trim()));
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&ran.stdout).map_err(|e| format!("cargo metadata printed something that is not JSON: {e}"))?;
    let members: Vec<&str> = metadata["workspace_members"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).collect();
    let dirs = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|package| package["id"].as_str().is_some_and(|id| members.contains(&id)))
        .filter_map(|package| package["manifest_path"].as_str())
        .filter_map(|path| Path::new(path).parent().and_then(|dir| dir.canonicalize().ok()))
        .collect();
    Ok(Some(dirs))
}

fn another_plot(dir: &Path, members: Option<&[PathBuf]>) -> bool {
    match members {
        Some(members) if dir.join("Cargo.toml").is_file() => {
            dir.canonicalize().map(|dir| !members.contains(&dir)).unwrap_or(true)
        }
        _ => false,
    }
}

fn collect(dir: &Path, members: Option<&[PathBuf]>, publishable: bool, out: &mut Vec<SourceFile>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || NOT_OURS.contains(&name) || another_plot(&path, members) {
                continue;
            }
            let inner = publishable_at(&path).unwrap_or(publishable);
            collect(&path, members, inner, out)?;
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        out.push(SourceFile { module: path.display().to_string(), text, publishable });
    }
    Ok(())
}
