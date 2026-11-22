use std::path::{Path, PathBuf};

use crate::places;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Spore,
    Sapling,
}

impl Tool {
    pub fn binaries(self) -> &'static [&'static str] {
        match self {
            Tool::Spore => &["spore"],
            Tool::Sapling => &["sapling", "sapling-view"],
        }
    }
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

pub fn cargo_bin() -> Result<PathBuf, String> {
    match std::env::var_os("CARGO_HOME") {
        Some(home) if !home.is_empty() => Ok(PathBuf::from(home).join("bin")),
        _ => std::env::home_dir().map(|home| home.join(".cargo/bin")).ok_or_else(|| "there is no home folder for ~/.cargo".to_string()),
    }
}

pub fn installed(tool: Tool, bin: &Path) -> bool {
    tool.binaries().iter().all(|name| bin.join(exe(name)).is_file())
}

pub fn install(tool: Tool, helpers: &Path, bin: &Path) -> Result<(), String> {
    let bin = places::made(bin.to_path_buf())?;
    for name in tool.binaries() {
        let from = helpers.join(exe(name));
        let bytes = std::fs::read(&from).map_err(|why| format!("{}: {why}", from.display()))?;
        let to = bin.join(exe(name));
        places::replace(&to, &bytes)?;
        executable(&to)?;
        eprintln!("Installed {}", to.display());
    }
    Ok(())
}

#[cfg(unix)]
fn executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|why| format!("{}: {why}", path.display()))
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> Result<(), String> {
    Ok(())
}
