use std::env;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::places;

const ZSH: &str = "#compdef acord\n_arguments '*:file or folder:_files'\n";
const BASH: &str = "complete -o default acord\n";
const FISH: &str = "complete -c acord -F\n";

#[cfg(target_os = "macos")]
fn launcher(app: &Path) -> String {
    format!("#!/bin/sh\nexec open -a '{}' \"$@\"\n", app.display())
}

#[cfg(not(target_os = "macos"))]
fn launcher(app: &Path) -> String {
    format!("#!/bin/sh\nnohup '{}' \"$@\" >/dev/null 2>&1 &\n", app.display())
}

pub fn install(app: &Path) -> Result<(), String> {
    let bin = places::made(places::bin_home()?)?;
    let command = bin.join("acord");
    places::replace(&command, launcher(app).as_bytes())?;
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).map_err(|why| format!("{}: {why}", command.display()))?;
    eprintln!("Installed the acord command: {}", command.display());
    if !on_path(&bin) {
        eprintln!("note: {} is not on your PATH", bin.display());
    }
    complete_zsh()?;
    complete("bash", places::data_home()?.join("bash-completion/completions"), "acord", BASH)?;
    complete("fish", places::config_home()?.join("fish/completions"), "acord.fish", FISH)
}

fn on_path(dir: &Path) -> bool {
    env::var_os("PATH").is_some_and(|path| env::split_paths(&path).any(|entry| entry == dir))
}

fn has(shell: &str) -> bool {
    Command::new(shell).args(["-c", "true"]).stdin(Stdio::null()).status().is_ok_and(|status| status.success())
}

fn complete(shell: &str, dir: PathBuf, file: &str, script: &str) -> Result<(), String> {
    if !has(shell) {
        return Ok(());
    }
    let dir = places::made(dir)?;
    places::replace(&dir.join(file), script.as_bytes())?;
    eprintln!("Installed {shell} completions for acord in {}", dir.display());
    Ok(())
}

fn complete_zsh() -> Result<(), String> {
    let dir = places::data_home()?.join("zsh/site-functions");
    complete("zsh", dir.clone(), "_acord", ZSH)?;
    if has("zsh") && !zsh_searches(&dir) {
        eprintln!("note: zsh does not search {0} for completions; add `fpath+=({0})` to ~/.zshrc before compinit", dir.display());
    }
    Ok(())
}

fn zsh_searches(dir: &Path) -> bool {
    let listed = Command::new("zsh").args(["-ic", "print -rl -- $fpath"]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    listed.is_ok_and(|listed| String::from_utf8_lossy(&listed.stdout).lines().any(|line| Path::new(line) == dir))
}
