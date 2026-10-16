use std::path::Path;

use toml_edit::{DocumentMut, Item, Table, Value};

pub fn stage_member(
    manifest: &str,
    was_at: &Path,
    marker: Option<&(String, Value)>,
) -> Result<String, String> {
    let mut doc: DocumentMut =
        manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
        absolute_paths(&mut doc, table, was_at);
    }
    if let Some(reached) = marker
        && doc.get("package").is_some()
        && doc.get("dependencies").and_then(|d| d.get("sapling")).is_none()
    {
        if doc.get("dependencies").is_none() {
            doc["dependencies"] = Item::Table(Table::new());
        }
        let mut entry = toml_edit::InlineTable::new();
        entry.insert(&reached.0, reached.1.clone());
        doc["dependencies"]["sapling"] = Item::Value(Value::InlineTable(entry));
    }
    Ok(doc.to_string())
}

pub fn plot_marker(root_manifest: &str) -> Option<(String, Value)> {
    let doc: DocumentMut = root_manifest.parse().ok()?;
    let entry = doc
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(|d| d.get("sapling"))
        .or_else(|| doc.get("dependencies").and_then(|d| d.get("sapling")))?;
    for how in ["path", "git", "version"] {
        if let Some(value) = entry.get(how).and_then(|v| v.as_value()) {
            return Some((how.to_string(), value.clone()));
        }
    }
    entry.as_str().map(|v| ("version".to_string(), Value::from(v)))
}

pub fn root_takes_harness(manifest: &Path, harness: &str) -> Result<(), String> {
    let text =
        std::fs::read_to_string(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let mut doc: DocumentMut =
        text.parse().map_err(|e| format!("{}: {e}", manifest.display()))?;

    if doc.get("workspace").is_none() {
        doc["workspace"] = Item::Table(Table::new());
    }
    let members = doc["workspace"]["members"].or_insert(Item::Value(Value::Array(
        toml_edit::Array::new(),
    )));
    if let Some(array) = members.as_array_mut()
        && !array.iter().any(|m| m.as_str() == Some(harness))
    {
        array.push(harness);
    }
    std::fs::write(manifest, doc.to_string()).map_err(|e| format!("{}: {e}", manifest.display()))
}

fn absolute_paths(doc: &mut DocumentMut, table: &str, was_at: &Path) {
    let named: Vec<String> = doc
        .get(table)
        .and_then(Item::as_table)
        .map(|t| t.iter().map(|(k, _)| k.to_string()).collect())
        .unwrap_or_default();
    for name in named {
        let Some(here) =
            doc[table][&name].get("path").and_then(|p| p.as_str()).map(str::to_string)
        else {
            continue;
        };
        if Path::new(&here).is_absolute() {
            continue;
        }
        if was_at.join(&here).join("Cargo.toml").exists() {
            continue;
        }
        doc[table][&name]["path"] = toml_edit::value(was_at.join(&here).display().to_string());
    }
}


pub fn marker_crate() -> std::path::PathBuf {
    let beside = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("sapling");
    beside.canonicalize().unwrap_or(beside)
}

pub fn marker_source() -> (String, Value) {
    match option_env!("CARGO_PKG_REPOSITORY") {
        Some(url) if !url.trim().is_empty() => ("git".to_string(), Value::from(url)),
        _ => ("path".to_string(), Value::from(marker_crate().display().to_string())),
    }
}

pub fn names_marker(manifest: &str) -> bool {
    let Ok(doc) = manifest.parse::<DocumentMut>() else { return false };
    ["dependencies", "dev-dependencies", "build-dependencies"]
        .iter()
        .any(|t| doc.get(t).and_then(|d| d.get("sapling")).is_some())
}

pub fn take_marker(manifest: &str, reached: (String, Value)) -> Result<String, String> {
    let mut doc: DocumentMut = manifest.parse().map_err(|e| format!("{e}"))?;
    if doc.get("dependencies").is_none() {
        doc["dependencies"] = Item::Table(Table::new());
    }
    let (how, where_) = reached;
    let mut entry = toml_edit::InlineTable::new();
    entry.insert(&how, where_);
    doc["dependencies"]["sapling"] = Item::Value(Value::InlineTable(entry));
    Ok(doc.to_string())
}

pub fn is_workspace(manifest: &str) -> bool {
    manifest.parse::<DocumentMut>().map(|d| d.get("workspace").is_some()).unwrap_or(false)
}

pub fn workspace_offers_marker(manifest: &str) -> bool {
    let Ok(doc) = manifest.parse::<DocumentMut>() else { return false };
    doc.get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(|d| d.get("sapling"))
        .is_some()
}

pub fn workspace_takes_marker(manifest: &str, reached: (String, Value)) -> Result<String, String> {
    let mut doc: DocumentMut = manifest.parse().map_err(|e| format!("{e}"))?;
    if doc.get("workspace").is_none() {
        doc["workspace"] = Item::Table(Table::new());
    }
    if doc["workspace"].get("dependencies").is_none() {
        doc["workspace"]["dependencies"] = Item::Table(Table::new());
    }
    let (how, where_) = reached;
    let mut entry = toml_edit::InlineTable::new();
    entry.insert(&how, where_);
    doc["workspace"]["dependencies"]["sapling"] = Item::Value(Value::InlineTable(entry));
    Ok(doc.to_string())
}

