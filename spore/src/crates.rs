use std::collections::HashMap;
use std::path::{Path, PathBuf};

use acord_core::interp::Stmt;
use acord_scion::LoadedShim;
use acord_scion::crate_shim::{self, CrateCall};

const CARGO_BIN: &str = if cfg!(windows) { "cargo.exe" } else { "cargo" };

const STAGED_PREFIX: &str = "acord_shim_";

const LIBRARY_EXTENSION: &str = if cfg!(target_os = "windows") {
    "dll"
} else if cfg!(target_os = "macos") {
    "dylib"
} else {
    "so"
};

const CACHE_MANIFEST: &str =
    "[package]\nname = \"acord_compilercache\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\n";

fn cargo_home() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("CARGO_HOME") {
        return Some(PathBuf::from(explicit));
    }
    let user = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(user).join(".cargo"))
}

pub fn cargo_path() -> PathBuf {
    if let Some(shim) = cargo_home().map(|h| h.join("bin").join(CARGO_BIN)) && shim.exists() {
        return shim;
    }
    if let Some(explicit) = std::env::var_os("CARGO") {
        return PathBuf::from(explicit);
    }
    if let Some(built_with) = option_env!("CARGO").map(PathBuf::from) && built_with.exists() {
        return built_with;
    }
    PathBuf::from(CARGO_BIN)
}

pub fn cargo(dir: &Path, command: &str) -> (bool, String) {
    let args: Vec<&str> = command.split_whitespace().skip(1).collect();
    match crate_shim::shim_cargo(cargo_path(), dir).args(&args).output() {
        Ok(out) => {
            let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
            said.push_str(&String::from_utf8_lossy(&out.stderr));
            let said = said.trim_end().to_string();
            let text = if said.is_empty() { format!("$ {command} — ok") } else { said };
            (out.status.success(), text)
        }
        Err(e) => (false, format!("$ {command} — cargo unavailable: {e}")),
    }
}

pub fn prepare(dir: &Path) {
    let _ = std::fs::create_dir_all(dir.join("src"));
    let _ = std::fs::remove_file(dir.join("rust-toolchain.toml"));
    let _ = std::fs::remove_file(dir.join(".cargo").join("config.toml"));
    let manifest = dir.join("Cargo.toml");
    if !manifest.exists() {
        let _ = std::fs::write(&manifest, CACHE_MANIFEST);
    }
    let lib_rs = dir.join("src").join("lib.rs");
    if !lib_rs.exists() {
        let _ = std::fs::write(&lib_rs, "\n");
    }
}

pub fn declared(dir: &Path) -> Vec<String> {
    let Ok(toml) = std::fs::read_to_string(dir.join("Cargo.toml")) else { return Vec::new() };
    let mut out = Vec::new();
    let mut in_deps = false;
    for line in toml.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_deps = line == "[dependencies]";
            continue;
        }
        if !in_deps || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, _)) = line.split_once('=') {
            let name = name.trim();
            if !name.is_empty() {
                out.push(name.to_string());
            }
        }
    }
    out
}

pub fn build(dir: &Path) -> Result<PathBuf, String> {
    let built = crate::shim_library(&cargo_path(), dir)?;
    let target = built.parent().ok_or_else(|| format!("{} sits in no directory", built.display()))?;
    staged(target, &built)
}

fn staged(target: &Path, built: &Path) -> Result<PathBuf, String> {
    use std::hash::Hasher;
    let bytes = std::fs::read(built).map_err(|e| format!("{}: {e}", built.display()))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hasher.write(&bytes);
    let staged = target.join(format!("{STAGED_PREFIX}{:016x}.{LIBRARY_EXTENSION}", hasher.finish()));
    if !staged.is_file() {
        let partial = staged.with_extension("partial");
        std::fs::write(&partial, &bytes).map_err(|e| format!("{}: {e}", partial.display()))?;
        std::fs::rename(&partial, &staged).map_err(|e| format!("{}: {e}", staged.display()))?;
    }
    unlink_staged_except(target, &staged);
    Ok(staged)
}

fn unlink_staged_except(target: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(target) else { return };
    for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
        let staged = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(STAGED_PREFIX));
        if staged && path != keep {
            let _ = std::fs::remove_file(&path);
        }
    }
}

pub fn probed(calls: Vec<CrateCall>, stmts: &[Stmt], probe: &Path) -> Vec<CrateCall> {
    let (mut calls, returned) = classified(calls, probe);
    calls.extend(crate_shim::collect_method_wrappers(stmts, &returned));
    calls
}

pub fn has_methods(calls: &[CrateCall]) -> bool {
    calls.iter().any(|call| call.receiver.is_some())
}

pub fn classified(mut calls: Vec<CrateCall>, probe: &Path) -> (Vec<CrateCall>, HashMap<String, String>) {
    crate_shim::classify_arg_kinds_from_path(probe, &mut calls);
    let returned = crate_shim::query_rettypenames_from_path(probe, &calls);
    for call in &mut calls {
        call.fallible = returned.get(&call.mangled).is_some_and(|type_name| crate_shim::is_result_type(type_name));
    }
    (calls, returned)
}

pub fn write_source(dir: &Path, source: &str) -> Result<(), String> {
    let lib_rs = dir.join("src").join("lib.rs");
    std::fs::write(&lib_rs, source).map_err(|e| format!("{}: {e}", lib_rs.display()))
}

pub fn load(path: &Path, calls: &[CrateCall]) -> Result<LoadedShim, String> {
    let mangled: Vec<String> = calls.iter().map(|c| c.mangled.clone()).collect();
    LoadedShim::load(path, &mangled)
}

pub fn shim(dir: &Path, stmts: &[Stmt]) -> Result<Option<LoadedShim>, String> {
    let mut stmts = stmts.to_vec();
    crate_shim::resolve_crate_aliases(&mut stmts);
    let wanted = crate_shim::crate_deps(&stmts);
    if wanted.is_empty() {
        return Ok(None);
    }
    prepare(dir);
    let present = declared(dir);
    for name in present.iter().filter(|name| !wanted.contains(name)) {
        cargo(dir, &format!("cargo remove {name}"));
    }
    for name in wanted.iter().filter(|name| !present.contains(name)) {
        let (added, said) = cargo(dir, &format!("cargo add {name}"));
        if !added {
            return Err(said);
        }
    }
    let calls = crate_shim::collect_crate_calls(&stmts);
    write_source(dir, &crate_shim::emit_probe_shim(&calls))?;
    let probe = build(dir)?;
    let mut calls = probed(calls, &stmts, &probe);
    if has_methods(&calls) {
        write_source(dir, &crate_shim::emit_probe_shim(&calls))?;
        calls = classified(calls, &build(dir)?).0;
    }
    write_source(dir, &crate_shim::emit_shim(&calls))?;
    let real = build(dir)?;
    load(&real, &calls).map(Some)
}

pub fn cache_for(file: &Path) -> Result<PathBuf, String> {
    use std::hash::{Hash, Hasher};
    let canonical = std::fs::canonicalize(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    canonical.hash(&mut hasher);
    let stem = canonical.file_stem().and_then(|s| s.to_str()).unwrap_or("cord");
    cache_named(&format!("{stem}-{:016x}", hasher.finish()))
}

pub fn cache_named(name: &str) -> Result<PathBuf, String> {
    Ok(crate::built::home()?.join("crates").join(name))
}

#[cfg(test)]
mod staged_shims {
    use super::*;

    #[test]
    fn a_shim_rebuilt_into_other_bytes_is_staged_at_a_path_of_its_own_and_the_same_bytes_at_the_same_path() {
        let debug = std::env::temp_dir().join(format!("acord-staged-shims-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&debug);
        std::fs::create_dir_all(&debug).expect("a scratch build folder");
        let built = debug.join(format!("libacord_compilercache.{LIBRARY_EXTENSION}"));
        let stage = |bytes: &[u8]| {
            std::fs::write(&built, bytes).expect("a library is built");
            staged(&debug, &built).expect("the library is staged")
        };
        let (first, again, rebuilt) = (stage(b"first build"), stage(b"first build"), stage(b"rebuilt against new dependencies"));
        let held = std::fs::read(&rebuilt).expect("the staged library is there");
        let kept = std::fs::read_dir(&debug).expect("the build folder lists").filter(|e| e.as_ref().is_ok_and(|e| e.path() != built)).count();
        std::fs::remove_dir_all(&debug).ok();
        assert_eq!((first == again, first == rebuilt, held, kept), (true, false, b"rebuilt against new dependencies".to_vec(), 1));
    }
}
