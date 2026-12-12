use std::path::{Path, PathBuf};

use crate::call::Call;
use crate::command::{Flavor, Plan};
use crate::read::{self, Kind};
use crate::workspace::{Compiler, Settings, Task};
use crate::{jobs, toolchain, units};

pub fn provide(backend: &Path, fork: &Compiler, home: &Path, call: &Call) -> Result<PathBuf, String> {
    let staged = backend
        .parent()
        .and_then(Path::file_name)
        .ok_or_else(|| format!("{} is not a staged code generator", backend.display()))?;
    let root = home.join("sysroot").join(staged);
    let ready = root.join("ready");
    let _lock = read::locked(&root, call)?;
    let built_with = format!("opt-level={} {}", crate::OPT_LEVEL, fork.rustflags.join(" "));
    if std::fs::read_to_string(&ready).is_ok_and(|was| was == built_with) && units_of_the_standard_library(&root).is_dir() {
        return Ok(root);
    }
    call.line(&call.style().line("Building", "the standard library through its code generator"));
    let source = prepared(&root, call)?;
    let settings = Settings {
        profile: "release",
        locked: false,
        offline: false,
        quiet: true,
        announced: None,
        target_dir: Some(root.join("build")),
        call: call.clone(),
    };
    let mut read = read::read_standard_library(&source, fork, &settings)?;
    for package in &mut read.packages {
        let profiles = &mut package.profiles;
        for profile in [&mut profiles.normal, &mut profiles.script, &mut profiles.host, &mut profiles.run_normal, &mut profiles.run_host] {
            profile.debuginfo = Some("2".to_string());
            if cfg!(target_vendor = "apple") {
                profile.split_debuginfo = Some("packed".to_string());
            }
        }
    }
    let units = units::units(&read, Task::Build)?;
    let jobs = crate::memory::jobs();
    let keeping = Compiler {
        rustc: fork.rustc.clone(),
        libraries: fork.libraries.clone(),
        sysroot: fork.sysroot.clone(),
        rustflags: fork.rustflags.iter().cloned().chain([format!("-Cllvm-args={}", clif_module::FLAG)]).collect(),
        llvm_for: fork.llvm_for.clone(),
    };
    let plan = Plan::new(&read, &units, &keeping, call, jobs);
    jobs::execute(&plan, jobs::Report { quiet: false, announced: None }).map_err(|why| format!("spore could not build the standard library: {why}"))?;
    let rustlib = root.join("lib").join("rustlib").join(&read.host);
    let lib = rustlib.join("lib");
    if lib.exists() {
        std::fs::remove_dir_all(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    }
    std::fs::create_dir_all(&lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    for (at, unit) in units.units.iter().enumerate() {
        if unit.run || read.packages[unit.package].targets[unit.target].kind == Kind::Script {
            continue;
        }
        for produced in plan.produced(at).into_iter().filter(|p| p.flavor != Flavor::Metadata) {
            let name = produced.path.file_name().ok_or_else(|| format!("{} names no file", produced.path.display()))?;
            let to = lib.join(name);
            std::fs::copy(&produced.path, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        }
    }
    let kept = units_of_the_standard_library(&root);
    std::fs::create_dir_all(&kept).map_err(|e| format!("{}: {e}", kept.display()))?;
    for module in crate::workspace::kept_units(&units, &plan, true) {
        let name = module.file_name().ok_or_else(|| format!("{} names no file", module.display()))?;
        std::fs::copy(&module, kept.join(name)).map_err(|e| format!("{}: {e}", module.display()))?;
    }
    let tools = toolchain::sysroot(call)?.join("lib").join("rustlib").join(&read.host).join("bin");
    let linked = rustlib.join("bin");
    if !linked.exists() {
        symlink(&tools, &linked)?;
    }
    std::fs::write(&ready, &built_with).map_err(|e| format!("{}: {e}", ready.display()))?;
    Ok(root)
}

static HELD: std::sync::Mutex<Vec<std::fs::File>> = std::sync::Mutex::new(Vec::new());

fn in_use(staged_home: &Path) -> PathBuf {
    staged_home.join("in-use")
}

pub fn hold(backend: &Path) -> Result<(), String> {
    if !backend.is_file() {
        return Err(format!("{} was removed before spore could hold it", backend.display()));
    }
    let staged_home = backend.parent().ok_or_else(|| format!("{} is not a staged code generator", backend.display()))?;
    let path = in_use(staged_home);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    file.lock_shared().map_err(|e| format!("{}: {e}", path.display()))?;
    HELD.lock().expect("no thread panics while holding the list of code generators in use").push(file);
    Ok(())
}

pub fn prune(home: &Path, keep: &std::ffi::OsStr, call: &Call) -> Result<(), String> {
    let backend_home = crate::backend::home(home);
    let _lock = read::locked(&backend_home, call)?;
    let staged = backend_home.join("build").join("clif");
    let sysroots = home.join("sysroot");
    let mut names: Vec<std::ffi::OsString> = Vec::new();
    for dir in [&staged, &sysroots] {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            let is_dir = entry.file_type().map_err(|e| format!("{}: {e}", entry.path().display()))?.is_dir();
            let name = entry.file_name();
            if is_dir && name != keep && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    for name in names {
        let staged_home = staged.join(&name);
        let lock = in_use(&staged_home);
        let held = match std::fs::OpenOptions::new().write(true).open(&lock) {
            Ok(file) => match file.try_lock() {
                Ok(()) => Some(file),
                Err(std::fs::TryLockError::WouldBlock) => continue,
                Err(std::fs::TryLockError::Error(e)) => return Err(format!("{}: {e}", lock.display())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("{}: {e}", lock.display())),
        };
        for dir in [staged_home, sysroots.join(&name)] {
            if dir.exists() {
                std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
        }
        drop(held);
    }
    Ok(())
}

pub fn units_of_the_standard_library(sysroot: &Path) -> PathBuf {
    sysroot.join("lib").join("rustlib").join("clif")
}

fn prepared(root: &Path, call: &Call) -> Result<PathBuf, String> {
    let from = toolchain::library_source(call)?;
    let source = root.join("src").join("library");
    if source.exists() {
        std::fs::remove_dir_all(&source).map_err(|e| format!("{}: {e}", source.display()))?;
    }
    copied(&from, &source)?;
    let patches = toolchain::sysroot(call)?.join("lib").join("rustlib").join("rustc-src").join("rust").join("compiler").join("rustc_codegen_cranelift").join("patches");
    let mut stdlib: Vec<PathBuf> = std::fs::read_dir(&patches)
        .map_err(|e| format!("{}: {e}", patches.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|n| n.to_string_lossy().contains("-stdlib-")))
        .collect();
    stdlib.sort();
    for patch in stdlib {
        let text = std::fs::read_to_string(&patch).map_err(|e| format!("{}: {e}", patch.display()))?;
        applied(&root.join("src"), &text).map_err(|why| format!("{}: {why}", patch.display()))?;
    }
    Ok(source)
}

fn copied(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let path = entry.path();
        let into = to.join(entry.file_name());
        match entry.file_type().map_err(|e| format!("{}: {e}", path.display()))?.is_dir() {
            true => copied(&path, &into)?,
            false => std::fs::copy(&path, &into).map(drop).map_err(|e| format!("{}: {e}", into.display()))?,
        }
    }
    Ok(())
}

pub fn applied(root: &Path, patch: &str) -> Result<(), String> {
    let mut file: Option<(PathBuf, String)> = None;
    let mut hunk: Option<(Vec<String>, Vec<String>)> = None;
    let finish_hunk = |file: &mut Option<(PathBuf, String)>, hunk: &mut Option<(Vec<String>, Vec<String>)>| -> Result<(), String> {
        let (Some((path, text)), Some((old, new))) = (file.as_mut(), hunk.take()) else { return Ok(()) };
        let old = old.join("\n") + "\n";
        let new = new.join("\n") + "\n";
        match text.matches(&old).count() {
            1 => {
                *text = text.replacen(&old, &new, 1);
                Ok(())
            }
            found => Err(format!("a change to {} matches {found} places, not one", path.display())),
        }
    };
    let write = |file: &mut Option<(PathBuf, String)>| -> Result<(), String> {
        if let Some((path, text)) = file.take() {
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    };
    for line in patch.lines() {
        if line.starts_with("diff --git ") || line == "-- " {
            finish_hunk(&mut file, &mut hunk)?;
            write(&mut file)?;
            continue;
        }
        if let Some(path) = line.strip_prefix("+++ b/") {
            let path = root.join(path);
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            file = Some((path, text));
            continue;
        }
        if line.starts_with("@@") {
            finish_hunk(&mut file, &mut hunk)?;
            hunk = Some((Vec::new(), Vec::new()));
            continue;
        }
        let Some((old, new)) = hunk.as_mut() else { continue };
        match line.split_at_checked(1) {
            Some((" ", rest)) => {
                old.push(rest.to_string());
                new.push(rest.to_string());
            }
            Some(("-", rest)) => old.push(rest.to_string()),
            Some(("+", rest)) => new.push(rest.to_string()),
            Some(("\\", _)) => {}
            _ if line.is_empty() => {
                old.push(String::new());
                new.push(String::new());
            }
            _ => {}
        }
    }
    finish_hunk(&mut file, &mut hunk)?;
    write(&mut file)
}

#[cfg(unix)]
fn symlink(from: &Path, to: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(from, to).map_err(|e| format!("{}: {e}", to.display()))
}

#[cfg(windows)]
fn symlink(from: &Path, to: &Path) -> Result<(), String> {
    std::os::windows::fs::symlink_dir(from, to).map_err(|e| format!("{}: {e}", to.display()))
}
