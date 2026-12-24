use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::place::{self, Image, Library, Placed};
use crate::program::Toolchain;
use crate::{diagnostics, Baseline, Session, SOURCE};

const TARGET: &str = "aarch64-apple-darwin";
const PLACED: &str = "placed";
const HOST: &str = "host";
const HOST_TARGET: &str = "/tmp/acord/placing-host";

fn here() {}

fn aborts_on_panic(library: &Path) -> bool {
    library.file_name().is_some_and(|name| name.to_string_lossy().starts_with("libpanic_abort-"))
}

fn libraries(toolchain: &Toolchain)-> Result<Vec<PathBuf>, String> {
    let folder = toolchain.target_libraries(TARGET);
    let entries = std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut rlibs: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|extension| extension == "rlib"))
        .filter(|path| !aborts_on_panic(path))
        .collect();
    rlibs.sort();
    Ok(rlibs)
}

fn artifact(records: &str) -> Option<PathBuf> {
    records
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|record| record["$message_type"] == "artifact" && record["emit"] == "obj")
        .and_then(|record| record["artifact"].as_str().map(PathBuf::from))
}

impl Session {
    pub fn placed(&mut self, folder: &Path, source: &str, baseline: Baseline) -> Result<Placed, String> {
        let objects = folder.join(PLACED);
        std::fs::create_dir_all(&objects).map_err(|e| format!("{}: {e}", objects.display()))?;
        let objects = std::fs::canonicalize(&objects).map_err(|e| format!("{}: {e}", objects.display()))?;
        let reply = self.compiled(folder, source, |program| program.call.emitting_objects(&objects).on_baseline(baseline))?;
        if reply.failed {
            let refused = diagnostics::in_source(&reply.diagnostics, SOURCE);
            return Err(refused.iter().map(|d| format!("{}: {}", d.line, d.message)).collect::<Vec<_>>().join("\n"));
        }
        let object = artifact(&reply.diagnostics).ok_or("the compiler wrote no object for the document")?;
        let bytes = std::fs::read(&object).map_err(|e| format!("{}: {e}", object.display()))?;
        if self.library.is_none() {
            self.library = Some(Library::of(&libraries(&self.toolchain)?)?);
        }
        let library = self.library.as_ref().expect("the library was just read");
        let image = Image::containing(here as *const () as usize)?;
        place::place(&[&bytes], &image, library)
    }
}

/// places the document into this process and calls its `extern "C" fn answer() -> i64`.
pub fn answered(folder: &str, source: &str) -> Result<i64, String> {
    let mut session = Session::started()?;
    let placed = session.placed(Path::new(folder), source, Baseline::F64)?;
    let answer = *placed.functions.get("answer").ok_or("the document defines no answer")?;
    let answer: extern "C" fn() -> i64 = unsafe { std::mem::transmute(answer) };
    Ok(answer())
}

fn host(toolchain: &Toolchain) -> Result<PathBuf, String> {
    static BUILDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _building = BUILDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    toolchain.emptied(Path::new(HOST_TARGET))?;
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("plots").join(HOST).join("Cargo.toml");
    let built = Command::new(toolchain.spore())
        .arg("build")
        .arg("--manifest-path")
        .arg(&manifest)
        .env("RUSTC", toolchain.rustc())
        .env("CARGO_TARGET_DIR", HOST_TARGET)
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .output()
        .map_err(|e| format!("cargo would not start: {e}"))?;
    match built.status.success() {
        true => Ok(Path::new(HOST_TARGET).join("debug").join(HOST)),
        false => Err(format!("the host did not build:\n{}", String::from_utf8_lossy(&built.stderr).trim())),
    }
}

/// what a host built by the `cordial` toolchain answers once it has placed the document into itself.
pub fn hosted(folder: &str, source: &str) -> Result<i64, String> {
    let host = host(&Toolchain::found()?)?;
    let mut child = Command::new(&host)
        .arg(folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{} would not start: {e}", host.display()))?;
    std::io::Write::write_all(&mut child.stdin.take().expect("the host's input is piped"), source.as_bytes())
        .map_err(|e| format!("the host would not read the document: {e}"))?;
    let ran = child.wait_with_output().map_err(|e| format!("the host could not be watched: {e}"))?;
    let stdout = String::from_utf8_lossy(&ran.stdout).trim().to_string();
    match ran.status.success() {
        true => stdout.parse().map_err(|_| format!("the host answered {stdout:?}")),
        false => Err(String::from_utf8_lossy(&ran.stderr).trim().to_string()),
    }
}
