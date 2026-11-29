use std::path::PathBuf;

pub const FILE: &str = "associations.md";

pub const STARTER: &str = "# File associations

Every extension listed below opens in Acord. Edit the list, save it, then press Apply in Settings.

- md
- markdown
- txt
- a
- cord
- toml
- rs
";

pub fn path() -> PathBuf {
    crate::acord_dir().join(FILE)
}

pub fn ensure() -> Result<PathBuf, String> {
    let path = path();
    if path.exists() {
        return Ok(path);
    }
    let dir = crate::acord_dir();
    std::fs::create_dir_all(&dir).map_err(|why| format!("{}: {why}", dir.display()))?;
    std::fs::write(&path, STARTER).map_err(|why| format!("{}: {why}", path.display()))?;
    Ok(path)
}

pub fn read() -> Result<Vec<String>, String> {
    let path = ensure()?;
    let text = std::fs::read_to_string(&path).map_err(|why| format!("{}: {why}", path.display()))?;
    extensions(&text).map_err(|why| format!("{}: {why}", path.display()))
}

pub fn extensions(text: &str) -> Result<Vec<String>, String> {
    let listed: Vec<String> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("- "))
        .map(extension)
        .collect::<Result<_, _>>()?;
    match listed.is_empty() {
        true => Err("the note lists no extensions".to_string()),
        false => Ok(listed),
    }
}

fn extension(item: &str) -> Result<String, String> {
    let bare = item.trim().trim_start_matches('.');
    let single = !bare.is_empty() && bare.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    match single {
        true => Ok(bare.to_string()),
        false => Err(format!("`- {item}` names no single extension")),
    }
}
