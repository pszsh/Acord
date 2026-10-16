use std::path::{Path, PathBuf};

pub const DECLARED: &str = "build";
pub const BY_DEFAULT: &str = "cargo build";

pub fn declared(stage: &Path) -> String {
    let said = std::fs::read_to_string(stage.join(DECLARED))
        .map(|t| t.trim().to_string())
        .unwrap_or_default();
    match said.is_empty() {
        true => BY_DEFAULT.to_string(),
        false => said,
    }
}

pub struct Built {
    pub binary: PathBuf,
}

pub fn run(
    said: &str,
    at: &Path,
    into: &Path,
    package: &str,
    carried: Option<&crate::prepare::Carried>,
) -> Result<Built, String> {
    let mut words = said.split_whitespace();
    let program = words.next().ok_or_else(|| format!("`{DECLARED}` names no command to run"))?;

    let mut building = std::process::Command::new(program);
    building
        .current_dir(at)
        .args(words)
        .args(["--package", package, "--message-format", "json-render-diagnostics"])
        .arg("--target-dir")
        .arg(into);
    if let Some(carried) = carried {
        carried.onto(&mut building);
    }

    let built = building.output().map_err(|e| format!("`{program}` would not start: {e}"))?;
    if !built.status.success() {
        return Err(String::from_utf8_lossy(&built.stderr).trim_end().to_string());
    }
    let binary = landed(&String::from_utf8_lossy(&built.stdout), package).ok_or_else(|| {
        format!("`{said}` built without ever saying where it put `{package}`")
    })?;
    Ok(Built { binary })
}

pub fn landed(out: &str, package: &str) -> Option<PathBuf> {
    out.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|said| said.get("reason").and_then(|r| r.as_str()) == Some("compiler-artifact"))
        .filter(|said| {
            said.get("target").and_then(|t| t.get("name")).and_then(|n| n.as_str()) == Some(package)
        })
        .find_map(|said| said.get("executable").and_then(|e| e.as_str()).map(PathBuf::from))
}
