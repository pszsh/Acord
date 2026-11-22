pub mod cli;
pub mod building;
pub mod codes;
pub mod connecting;
pub mod hook;
pub mod extract;
pub mod ignore;
pub mod manifest;
pub mod ordinary;
pub mod paths;
pub mod prepare;
pub mod structure;
pub mod run;
pub mod sandbox;
pub mod score;
pub mod seeding;
pub mod session;
pub mod stage;
pub mod surface;

#[cfg(test)]
mod tests;

pub use structure::{Check, GrowthId, Kind, NodeId, Tests};
pub use run::{render, Report, Verdict};
pub use surface::{CallSite, Item, Surface, Visibility};

use std::path::Path;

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
        collect(dir, publishable, &mut out)?;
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

fn collect(dir: &Path, publishable: bool, out: &mut Vec<SourceFile>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || NOT_OURS.contains(&name) {
                continue;
            }
            let inner = publishable_at(&path).unwrap_or(publishable);
            collect(&path, inner, out)?;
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
