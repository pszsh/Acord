use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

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

pub fn built_library(mut cargo: Command, manifest: &Path, profile: crate::profile::Profile) -> Result<PathBuf, String> {
    cargo.args(["build", "--lib", "--message-format=json-render-diagnostics"]).args(profile.cargo_args()).arg("--manifest-path").arg(manifest);
    let built = cargo.output().map_err(|e| format!("cargo would not start: {e}"))?;
    if !built.status.success() {
        return Err(String::from_utf8_lossy(&built.stderr).trim_end().to_string());
    }
    let manifest = std::fs::canonicalize(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let ours = |message: &serde_json::Value| {
        message["reason"] == "compiler-artifact"
            && message["manifest_path"].as_str().and_then(|path| std::fs::canonicalize(path).ok()).as_deref() == Some(manifest.as_path())
    };
    String::from_utf8_lossy(&built.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(ours)
        .flat_map(|message| message["filenames"].as_array().cloned().unwrap_or_default())
        .filter_map(|name| name.as_str().map(PathBuf::from))
        .find(|name| name.to_string_lossy().ends_with(std::env::consts::DLL_SUFFIX))
        .ok_or_else(|| format!("cargo built {} and made no {} library", manifest.display(), std::env::consts::DLL_SUFFIX))
}

pub fn shim_library(cargo: &Path, dir: &Path) -> Result<PathBuf, String> {
    let dir = std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    built_library(acord_scion::crate_shim::shim_cargo(cargo, &dir), &dir.join("Cargo.toml"), crate::profile::Profile::Run)
}
