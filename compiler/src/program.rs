use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use crate::wire::Call;

pub const SOURCE: &str = "src/main.rs";
const NAME: &str = "document";
const MANIFEST: &str = "[package]\nname = \"document\"\nversion = \"0.1.0\"\nedition = \"cordial\"\n\n[workspace]\n";

pub struct Toolchain {
    bin: PathBuf,
    spore: PathBuf,
}

impl Toolchain {
    pub fn found() -> Result<Toolchain, String> {
        let bin = acord_setup::places::spore_toolchain()?.join("bin");
        let cargo_home = match std::env::var_os("CARGO_HOME") {
            Some(home) => PathBuf::from(home),
            None => std::env::home_dir().ok_or("there is no home folder to find spore in")?.join(".cargo"),
        };
        let spore = cargo_home.join("bin").join(format!("spore{}", std::env::consts::EXE_SUFFIX));
        let toolchain = Toolchain { bin, spore };
        for tool in [toolchain.spore(), toolchain.rustc(), toolchain.driver()] {
            if !tool.is_file() {
                return Err(format!("the cordial toolchain has no {}", tool.display()));
            }
        }
        Ok(toolchain)
    }

    fn tool(&self, name: &str) -> PathBuf {
        self.bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }

    pub fn spore(&self) -> PathBuf {
        self.spore.clone()
    }

    pub fn rustc(&self) -> PathBuf {
        self.tool("rustc")
    }

    fn rustlib(&self) -> PathBuf {
        self.bin.parent().expect("a toolchain's bin sits in its sysroot").join("lib").join("rustlib")
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub fn target_libraries(&self, target: &str) -> PathBuf {
        self.rustlib().join(target).join("lib")
    }

    fn libraries_modified(&self) -> Result<Option<SystemTime>, String> {
        let mut newest = None;
        for target in listed(&self.rustlib())? {
            let libraries = target.join("lib");
            if libraries.is_dir() {
                for library in listed(&libraries)? {
                    newest = newest.max(Some(modified(&library)?));
                }
            }
        }
        Ok(newest)
    }

    pub fn driver(&self) -> PathBuf {
        self.tool("cordial-driver")
    }

    /// empties a build folder made by another build of rustc, whose version string reads the same
    pub fn emptied(&self, target: &Path) -> Result<(), String> {
        let stamp = format!("{:?} {:?}", modified(&self.rustc())?, self.libraries_modified()?);
        let stamp_file = target.join("toolchain");
        if std::fs::read_to_string(&stamp_file).is_ok_and(|held| held == stamp) {
            return Ok(());
        }
        if target.exists() {
            std::fs::remove_dir_all(target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
        std::fs::create_dir_all(target).map_err(|e| format!("{}: {e}", target.display()))?;
        std::fs::write(&stamp_file, stamp).map_err(|e| format!("{}: {e}", stamp_file.display()))
    }
}

/// a document's crate on disk: its manifest, the compiler call cargo makes for it, and the program built.
pub struct Program {
    pub folder: PathBuf,
    pub source: PathBuf,
    pub call: Call,
    pub binary: PathBuf,
}

fn modified(path: &Path) -> Result<SystemTime, String> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified()).map_err(|e| format!("{}: {e}", path.display()))
}

fn listed(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let unread = |e: std::io::Error| format!("{}: {e}", folder.display());
    std::fs::read_dir(folder).map_err(unread)?.map(|entry| entry.map(|entry| entry.path()).map_err(unread)).collect()
}

fn written(path: &Path, text: &str) -> Result<(), String> {
    if std::fs::read_to_string(path).is_ok_and(|held| held == text) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn recorded_by_cargo(toolchain: &Toolchain, folder: &Path, calls: &Path) -> Result<(), String> {
    let built = Command::new(toolchain.spore())
        .arg("build")
        .arg("--manifest-path")
        .arg(folder.join("Cargo.toml"))
        .env("RUSTC", toolchain.rustc())
        .env("RUSTC_WORKSPACE_WRAPPER", toolchain.driver())
        .env("CORDIAL_CALLS", calls)
        .env("CARGO_TARGET_DIR", folder.join("target"))
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .current_dir(folder)
        .output()
        .map_err(|e| format!("cargo would not start: {e}"))?;
    match calls.join(format!("{NAME}-bin")).is_file() {
        true => Ok(()),
        false => Err(format!("cargo made no compiler call for the document:\n{}", String::from_utf8_lossy(&built.stderr).trim())),
    }
}

impl Program {
    pub fn prepared(toolchain: &Toolchain, folder: &Path, first: &str) -> Result<Program, String> {
        written(&folder.join("Cargo.toml"), MANIFEST)?;
        written(&folder.join(SOURCE), first)?;
        let folder = std::fs::canonicalize(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let target = folder.join("target");
        toolchain.emptied(&target)?;
        let calls = target.join("calls");
        let recorded = calls.join(format!("{NAME}-bin"));
        if !recorded.is_file() {
            recorded_by_cargo(toolchain, &folder, &calls)?;
        }
        let call = Call::read(&recorded)?;
        let out_dir = call.argument("--out-dir").ok_or("the recorded call names no output folder")?;
        let extra = call.codegen("extra-filename").unwrap_or("");
        let binary = Path::new(out_dir).join(format!("{NAME}{extra}{}", std::env::consts::EXE_SUFFIX));
        Ok(Program { source: folder.join(SOURCE), folder, call, binary })
    }
}
