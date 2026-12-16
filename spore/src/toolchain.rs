use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Toolchain {
    pub sysroot: PathBuf,
    pub version: String,
}

fn printed(command: &mut Command) -> Result<String, String> {
    let output = command.output().map_err(|e| format!("{:?} could not be run: {e}", command.get_program()))?;
    match output.status.success() {
        true => String::from_utf8(output.stdout).map_err(|_| "rustc printed text that is not UTF-8".to_string()),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
    }
}

fn rustup_rustc() -> Result<PathBuf, String> {
    let home = match std::env::var_os("CARGO_HOME") {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from(std::env::var_os("HOME").ok_or("spore finds rustup through HOME, and HOME is not set")?).join(".cargo"),
    };
    let rustc = home.join("bin").join("rustc");
    match rustc.exists() {
        true => Ok(rustc),
        false => Err(format!("spore runs the project's toolchain through rustup, and {} is not there", rustc.display())),
    }
}

impl Toolchain {
    pub fn of(project: &Path) -> Result<Toolchain, String> {
        let sysroot = PathBuf::from(printed(Command::new(rustup_rustc()?).args(["--print", "sysroot"]).current_dir(project))?.trim());
        let version = printed(Command::new(sysroot.join("bin").join("rustc")).arg("-vV"))?;
        Ok(Toolchain { sysroot, version })
    }

    pub fn rustc(&self) -> PathBuf {
        self.sysroot.join("bin").join("rustc")
    }

    pub fn cargo(&self) -> Command {
        let mut cargo = Command::new(self.sysroot.join("bin").join("cargo"));
        cargo.env("RUSTC", self.rustc()).env_remove("RUSTC_WRAPPER").env_remove("RUSTC_WORKSPACE_WRAPPER");
        cargo
    }
}
