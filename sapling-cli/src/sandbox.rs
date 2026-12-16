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

pub fn taken(stage: &Path) -> Result<Option<std::fs::File>, String> {
    let at = stage.with_extension("lock");
    if let Some(parent) = at.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&at).map_err(|e| format!("{}: {e}", at.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", at.display())),
    }
}

pub fn held(stage: &Path) -> Result<std::fs::File, String> {
    if let Some(file) = taken(stage)? {
        return Ok(file);
    }
    let at = stage.with_extension("lock");
    eprintln!("Waiting for another sapling run in this plot to finish ({})", at.display());
    let file = std::fs::OpenOptions::new().write(true).open(&at).map_err(|e| format!("{}: {e}", at.display()))?;
    file.lock().map_err(|e| format!("{}: {e}", at.display()))?;
    Ok(file)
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
        if at.is_symlink() {
            if std::fs::read_link(&landing).ok() != Some(std::fs::read_link(&at).map_err(|e| format!("{}: {e}", at.display()))?) {
                removed(&landing)?;
                relinked(&at, &landing)?;
            }
            continue;
        }
        if landing.is_symlink() {
            removed(&landing)?;
        }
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
        removed(&at)?;
    }
    Ok(())
}

fn removed(at: &Path) -> Result<(), String> {
    let kind = match std::fs::symlink_metadata(at) {
        Ok(meta) => meta.file_type(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", at.display())),
    };
    match kind.is_dir() {
        true => std::fs::remove_dir_all(at),
        false => std::fs::remove_file(at),
    }
    .map_err(|e| format!("{}: {e}", at.display()))
}

#[cfg(unix)]
fn relinked(link: &Path, landing: &Path) -> Result<(), String> {
    let target = std::fs::read_link(link).map_err(|e| format!("{}: {e}", link.display()))?;
    std::os::unix::fs::symlink(&target, landing).map_err(|e| format!("{}: {e}", landing.display()))
}

#[cfg(windows)]
fn relinked(link: &Path, landing: &Path) -> Result<(), String> {
    let target = std::fs::read_link(link).map_err(|e| format!("{}: {e}", link.display()))?;
    let made = match link.is_dir() {
        true => std::os::windows::fs::symlink_dir(&target, landing),
        false => std::os::windows::fs::symlink_file(&target, landing),
    };
    made.map_err(|e| format!("{}: {e}", landing.display()))
}

fn copy_plot(from: &Path, to: &Path) -> Result<(), String> {
    let walk = ignore::WalkBuilder::new(from)
        .hidden(true)
        .ignore(false)
        .git_ignore(false)
        .git_global(false)
        .git_exclude(false)
        .parents(false)
        .filter_entry(|entry| entry.file_name().to_str().is_none_or(|name| !LEAVE.contains(&name)))
        .build();
    for entry in walk {
        let entry = entry.map_err(|e| e.to_string())?;
        let at = entry.path();
        let rest = at.strip_prefix(from).map_err(|_| format!("{} sits outside {}", at.display(), from.display()))?;
        let landing = to.join(rest);
        if entry.path_is_symlink() {
            relinked(at, &landing)?;
            continue;
        }
        if entry.file_type().is_some_and(|kind| kind.is_dir()) {
            std::fs::create_dir_all(&landing).map_err(|e| format!("{}: {e}", landing.display()))?;
            continue;
        }
        if at.file_name().is_some_and(|name| name == "Cargo.toml") {
            let text = std::fs::read_to_string(at).map_err(|e| format!("{}: {e}", at.display()))?;
            let was_at = at.parent().unwrap_or(from);
            std::fs::write(&landing, crate::manifest::stage_member(&text, was_at, from)?)
                .map_err(|e| format!("{}: {e}", landing.display()))?;
            continue;
        }
        std::fs::copy(at, &landing).map_err(|e| format!("{} to {}: {e}", at.display(), landing.display()))?;
    }
    Ok(())
}

#[cfg(unix)]
pub fn arrived(name: &str, linked: bool) -> Result<String, String> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let scratch = std::env::temp_dir().join(format!("sapling-arrived-{}-{next}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let plot = scratch.join("plot");
    let made = |path: &Path| std::fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()));
    let written = |path: &Path, text: &str| std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()));
    made(&plot.join("src"))?;
    written(&plot.join("Cargo.toml"), "[package]\nname = \"arrived\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[workspace]\n")?;
    written(&plot.join("src/lib.rs"), "")?;
    written(&plot.join(".gitignore"), &format!("{name}\n"))?;
    let at = plot.join(name);
    if let Some(folder) = at.parent() {
        made(folder)?;
    }
    match linked {
        true => std::os::unix::fs::symlink("winit/examples", &at).map_err(|e| format!("{}: {e}", at.display()))?,
        false => written(&at, "kept")?,
    }
    let stage = scratch.join("stage");
    copied(&plot, &scratch.join("fresh"))?;
    settled(&scratch.join("fresh"), &stage)?;
    let landed = stage.join(name);
    let answer = match (std::fs::read_link(&landed), std::fs::read_to_string(&landed)) {
        (Ok(target), _) => format!("link to {}", target.display()),
        (Err(_), Ok(text)) => text,
        (Err(_), Err(_)) => "absent".to_string(),
    };
    std::fs::remove_dir_all(&scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
    Ok(answer)
}
