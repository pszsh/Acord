use std::path::Path;

pub const ASKED: &str = "asked-about-git";
pub const ENTRY: &str = ".sapling/";

pub fn listed(gitignore: &str) -> bool {
    gitignore.lines().any(|l| l.trim().trim_end_matches('/') == ".sapling")
}

pub fn worth_asking(stage_dir: &Path, root: &Path) -> bool {
    if stage_dir.join(ASKED).exists() || !root.join(".git").exists() {
        return false;
    }
    !listed(&std::fs::read_to_string(root.join(".gitignore")).unwrap_or_default())
}

pub fn with_sapling(existing: &str) -> String {
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(ENTRY);
    out.push('\n');
    out
}

pub fn remember_asked(stage_dir: &Path) {
    let _ = std::fs::write(stage_dir.join(ASKED), "");
}
