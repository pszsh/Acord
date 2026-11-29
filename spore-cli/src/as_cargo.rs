use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::call::Call;
use crate::workspace::{self, Built, Scope, Task};
use crate::{BUILD_TAKES, Input, RUN_TAKES, named, named_input};

pub const REAL_CARGO: &str = "SPORE_CARGO";

pub fn invoked() -> bool {
    std::env::args_os().next().is_some_and(|first| Path::new(&first).file_stem().is_some_and(|stem| stem == "cargo"))
}

pub fn standing_in(call: &Call, home: &Path) -> Result<Call, String> {
    let folder = home.join("cargo");
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let link = folder.join(if cfg!(windows) { "cargo.exe" } else { "cargo" });
    if std::fs::read_link(&link).ok().as_deref() != Some(call.spore.as_path()) {
        let _ = std::fs::remove_file(&link);
        linked(&call.spore, &link)?;
    }
    let path = call.var("PATH").unwrap_or_default();
    let mut added = call.added.clone();
    if call.var(REAL_CARGO).is_none()
        && let Some(real) = std::env::split_paths(&path).filter(|dir| *dir != folder).map(|dir| dir.join(link.file_name().unwrap_or_default())).find(|cargo| cargo.is_file())
    {
        added.push((REAL_CARGO.to_string(), real.into_os_string()));
    }
    let shimmed = std::env::join_paths(std::iter::once(folder.clone()).chain(std::env::split_paths(&path).filter(|dir| *dir != folder)))
        .map_err(|e| format!("spore could not put itself on the PATH: {e}"))?;
    added.push(("PATH".to_string(), shimmed));
    Ok(Call { added, ..call.clone() })
}

#[cfg(unix)]
fn linked(spore: &Path, link: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(spore, link).map_err(|e| format!("{}: {e}", link.display()))
}

#[cfg(windows)]
fn linked(spore: &Path, link: &Path) -> Result<(), String> {
    std::fs::copy(spore, link).map(drop).map_err(|e| format!("{}: {e}", link.display()))
}

pub fn dispatched(args: &[String], call: &Call) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some(toolchain) if toolchain.starts_with('+') => handed(args, call),
        Some("build") => cargo_build(&args[1..], call),
        Some("run") => crate::dispatch(args, call, None, &mut Vec::new()),
        Some("metadata") => crate::dispatch(args, call, None, &mut Vec::new()),
        Some("install") if args.iter().any(|arg| arg == "--path" || arg.starts_with("--path=")) => install(&args[1..], call),
        Some(command) => match crate::aliases::read(call)?.into_iter().find(|alias| alias.name == command) {
            Some(alias) => crate::dispatch(&alias.expanded(&args[1..]), call, Some(&alias.base), &mut vec![alias.name]),
            None => handed(args, call),
        },
        None => handed(args, call),
    }
}

fn handed(args: &[String], call: &Call) -> Result<u8, String> {
    let real = call.var(REAL_CARGO).ok_or_else(|| format!("`cargo {}` is cargo's to run, and no cargo is installed", args.join(" ")))?;
    let mut cargo = call.command(real);
    cargo.args(args);
    let status = call.shown(&mut cargo).map_err(|e| format!("spore could not start cargo: {e}"))?;
    Ok(crate::exit_code(status))
}

pub fn cargo_build(args: &[String], call: &Call) -> Result<u8, String> {
    let named = named("build", args, BUILD_TAKES)?;
    let Input::Scope(scope) = named_input(&named, &call.here, None, "build", BUILD_TAKES)? else {
        return Err(format!("`cargo build` takes a package, and {} is a file", named.word.unwrap_or_default()));
    };
    let built = workspace::build(Task::Build, &scope, &crate::spore_compiler(call)?, &named.settings(call))?;
    let profile = if named.release { "release" } else { "debug" };
    placed(&built, &built.target_dir.join(profile))?;
    Ok(0)
}

fn install(args: &[String], call: &Call) -> Result<u8, String> {
    let named = named("install", args, RUN_TAKES)?;
    let path = named.path.clone().ok_or("`cargo install` needs `--path`")?;
    let built = workspace::build(Task::Build, &Scope::Directory(path), &crate::spore_compiler(call)?, &named.settings(call))?;
    let root = match (&named.root, call.var("CARGO_INSTALL_ROOT")) {
        (Some(root), _) => root.clone(),
        (None, Some(root)) => PathBuf::from(root),
        (None, None) => cargo::context::homedir(&call.here).ok_or("spore could not find cargo's home directory")?,
    };
    for installed in placed(&built, &root.join("bin"))? {
        call.line(&call.style().line("Installed", &installed.display().to_string()));
    }
    Ok(0)
}

pub fn placed(built: &Built, folder: &Path) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut placed = Vec::new();
    for made in built.binaries.iter().chain(&built.cdylibs) {
        let name: OsString = made.file_name().ok_or_else(|| format!("{} has no file name", made.display()))?.to_os_string();
        let copy = folder.join(name);
        let _ = std::fs::remove_file(&copy);
        std::fs::copy(made, &copy).map_err(|e| format!("{}: {e}", copy.display()))?;
        placed.push(copy);
    }
    Ok(placed)
}
