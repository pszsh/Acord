use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::call::Call;

pub const TOOLCHAIN: &str = "nightly-2026-10-07";

pub fn rustc(call: &Call) -> Result<PathBuf, String> {
    let mut which = rustup(call)?;
    which.args(["which", "--toolchain", TOOLCHAIN, "rustc"]).env("RUSTUP_AUTO_INSTALL", "0");
    let out = call.captured(&mut which).map_err(|e| not_started(&which, e))?;
    match out.status.success() {
        true => Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())),
        false => Err(format!("rustup could not find the {TOOLCHAIN} toolchain's rustc")),
    }
}

pub fn sysroot(call: &Call) -> Result<PathBuf, String> {
    let rustc = rustc(call)?;
    let out = call
        .command(&rustc)
        .args(["--print", "sysroot"])
        .output()
        .map_err(|e| format!("spore could not start {}: {e}", rustc.display()))?;
    match out.status.success() {
        true => Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())),
        false => Err(format!("rustc could not print the {TOOLCHAIN} toolchain's sysroot")),
    }
}

pub fn libraries(call: &Call) -> Result<PathBuf, String> {
    Ok(sysroot(call)?.join("lib"))
}

pub fn provide(call: &Call) -> Result<(), String> {
    if nightly_installed(call)? {
        return Ok(());
    }
    call.line(&call.style().line("Installing", &format!("the {TOOLCHAIN} toolchain")));
    install(call, &["toolchain", "install", TOOLCHAIN, "--profile", "minimal", "--no-self-update"], TOOLCHAIN)
}

pub const COMPONENTS: [&str; 2] = ["rustc-dev", "rust-src"];

pub fn library_source(call: &Call) -> Result<PathBuf, String> {
    let source = sysroot(call)?.join("lib").join("rustlib").join("src").join("rust").join("library");
    match source.join("Cargo.toml").is_file() {
        true => Ok(source),
        false => Err(format!("spore builds the standard library from {}, and it is not there", source.display())),
    }
}

pub fn provide_component(call: &Call, component: &str) -> Result<(), String> {
    provide(call)?;
    if listed(&installed_components(call)?, component) {
        return Ok(());
    }
    call.line(&call.style().line("Adding", &format!("{component} to the {TOOLCHAIN} toolchain")));
    install(call, &["component", "add", component, "--toolchain", TOOLCHAIN], component)
}

pub fn listed(installed: &str, component: &str) -> bool {
    installed.lines().any(|line| line == component || line.starts_with(&format!("{component}-")))
}

fn installed_components(call: &Call) -> Result<String, String> {
    let mut list = rustup(call)?;
    list.args(["component", "list", "--installed", "--toolchain", TOOLCHAIN]);
    let out = call.captured(&mut list).map_err(|e| not_started(&list, e))?;
    match out.status.success() {
        true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        false => Err(format!("rustup could not list the {TOOLCHAIN} toolchain's components")),
    }
}

fn nightly_installed(call: &Call) -> Result<bool, String> {
    let mut which = rustup(call)?;
    which
        .args(["which", "--toolchain", TOOLCHAIN, "rustc"])
        .env("RUSTUP_AUTO_INSTALL", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let status = which.status().map_err(|e| not_started(&which, e))?;
    Ok(status.success())
}

fn install(call: &Call, args: &[&str], what: &str) -> Result<(), String> {
    let mut rustup = rustup(call)?;
    rustup.args(args);
    let status = call.shown(&mut rustup).map_err(|e| not_started(&rustup, e))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("rustup could not install {what}")),
    }
}

pub fn rustup_path(call: &Call) -> Result<PathBuf, String> {
    let home = cargo::context::homedir(&call.here).ok_or("spore could not find cargo's home directory")?;
    Ok(home.join("bin").join(format!("rustup{}", std::env::consts::EXE_SUFFIX)))
}

fn rustup(call: &Call) -> Result<Command, String> {
    Ok(call.command(rustup_path(call)?))
}

fn not_started(rustup: &Command, e: std::io::Error) -> String {
    format!("spore could not start rustup at {}: {e}", std::path::Path::new(rustup.get_program()).display())
}
