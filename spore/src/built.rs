use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::toolchain::Toolchain;

pub struct Sources {
    pub kind: &'static str,
    pub product: &'static str,
    pub files: &'static [(&'static str, &'static str)],
}

pub fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".spore"))
        .ok_or_else(|| "spore keeps its files in ~/.spore, and HOME is not set".to_string())
}

fn folder(sources: &Sources, toolchain: &Toolchain) -> Result<PathBuf, String> {
    let mut hasher = std::hash::DefaultHasher::new();
    (sources.files, &toolchain.version).hash(&mut hasher);
    Ok(home()?.join(sources.kind).join(format!("{:016x}", hasher.finish())))
}

fn written(path: &Path, text: &str) -> Result<(), String> {
    let folder = path.parent().ok_or_else(|| format!("{} has no folder", path.display()))?;
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn built(sources: &Sources, toolchain: &Toolchain) -> Result<PathBuf, String> {
    let folder = folder(sources, toolchain)?;
    let target = folder.join("target");
    let product = target.join("release").join(sources.product);
    if product.exists() {
        return Ok(product);
    }
    for (path, text) in sources.files {
        written(&folder.join(path), text)?;
    }
    let output = toolchain
        .cargo()
        .args(["build", "--release", "--manifest-path"])
        .arg(folder.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .map_err(|e| format!("spore could not run cargo to build its {}: {e}", sources.kind))?;
    match output.status.success() {
        true => Ok(product),
        false => Err(format!("spore could not build its {}:\n{}", sources.kind, String::from_utf8_lossy(&output.stderr).trim())),
    }
}
