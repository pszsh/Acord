use std::path::Path;

const LEAVE: &[&str] = &["target", "node_modules"];

pub fn package_name(root: &Path) -> Result<String, String> {
    let manifest = root.join("Cargo.toml");
    let text =
        std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let doc: toml_edit::DocumentMut =
        text.parse().map_err(|e| format!("{}: {e}", manifest.display()))?;
    doc.get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("{} names no package", manifest.display()))
}

pub fn module_of(root: &Path, source: &str) -> Option<String> {
    let rest = Path::new(source).strip_prefix(root.join("src")).ok()?;
    let mut parts: Vec<String> = rest
        .parent()
        .into_iter()
        .flat_map(|p| p.components())
        .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
        .collect();
    let stem = rest.file_stem()?.to_str()?;
    if !matches!(stem, "lib" | "main" | "mod") {
        parts.push(stem.to_string());
    }
    Some(parts.join("::"))
}

pub fn copied(plot: &Path, into: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(into);
    copy_plot(plot, into)?;
    let manifest = into.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    std::fs::write(&manifest, crate::manifest::unwinding(&text, plot)?).map_err(|e| format!("{}: {e}", manifest.display()))
}

pub fn settled(fresh: &Path, onto: &Path) -> Result<(), String> {
    std::fs::create_dir_all(onto).map_err(|e| format!("{}: {e}", onto.display()))?;
    let wanted = std::fs::read_dir(fresh).map_err(|e| format!("{}: {e}", fresh.display()))?;
    let mut kept = std::collections::BTreeSet::new();
    for entry in wanted {
        let at = entry.map_err(|e| e.to_string())?.path();
        let Some(name) = at.file_name().map(|n| n.to_os_string()) else { continue };
        let landing = onto.join(&name);
        kept.insert(name);
        if at.is_dir() {
            if landing.is_file() {
                std::fs::remove_file(&landing).map_err(|e| format!("{}: {e}", landing.display()))?;
            }
            settled(&at, &landing)?;
            continue;
        }
        if landing.is_dir() {
            std::fs::remove_dir_all(&landing).map_err(|e| format!("{}: {e}", landing.display()))?;
        }
        let bytes = std::fs::read(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        if std::fs::read(&landing).ok().as_deref() != Some(bytes.as_slice()) {
            std::fs::write(&landing, &bytes).map_err(|e| format!("{}: {e}", landing.display()))?;
        }
    }
    let present = std::fs::read_dir(onto).map_err(|e| format!("{}: {e}", onto.display()))?;
    for entry in present {
        let at = entry.map_err(|e| e.to_string())?.path();
        if at.file_name().is_some_and(|name| kept.contains(name)) {
            continue;
        }
        match at.is_dir() {
            true => std::fs::remove_dir_all(&at),
            false => std::fs::remove_file(&at),
        }
        .map_err(|e| format!("{}: {e}", at.display()))?;
    }
    Ok(())
}

fn copy_plot(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let entries = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for entry in entries {
        let at = entry.map_err(|e| e.to_string())?.path();
        let Some(name) = at.file_name().and_then(|n| n.to_str()) else { continue };
        if LEAVE.contains(&name) || name.starts_with('.') {
            continue;
        }
        let landing = to.join(name);
        if at.is_dir() {
            copy_plot(&at, &landing)?;
            continue;
        }
        if name == "Cargo.toml" {
            let text = std::fs::read_to_string(&at).map_err(|e| format!("{}: {e}", at.display()))?;
            let was_at = at.parent().unwrap_or(from);
            std::fs::write(&landing, crate::manifest::stage_member(&text, was_at)?)
                .map_err(|e| format!("{}: {e}", landing.display()))?;
            continue;
        }
        std::fs::copy(&at, &landing).map_err(|e| format!("{}: {e}", at.display()))?;
    }
    Ok(())
}
