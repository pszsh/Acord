use std::path::Path;

use toml_edit::{DocumentMut, Item, Table};

pub fn stage_member(manifest: &str, was_at: &Path) -> Result<String, String> {
    let mut doc: DocumentMut =
        manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
        absolute_paths(&mut doc, table, was_at);
    }
    Ok(doc.to_string())
}

pub fn unwinding(manifest: &str, was_at: &Path) -> Result<String, String> {
    let mut doc: DocumentMut = manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    let profiles = doc.entry("profile").or_insert_with(|| Item::Table(Table::new()));
    let profiles = profiles.as_table_mut().ok_or_else(|| format!("{}: `profile` is not a table", was_at.display()))?;
    profiles.set_implicit(true);
    let spore = profiles.entry(spore_cli::workspace::PROFILE).or_insert_with(|| Item::Table(Table::new()));
    let spore = spore.as_table_mut().ok_or_else(|| format!("{}: `profile.{}` is not a table", was_at.display(), spore_cli::workspace::PROFILE))?;
    if !spore.contains_key("inherits") {
        spore["inherits"] = toml_edit::value("release");
    }
    spore["panic"] = toml_edit::value("unwind");
    Ok(doc.to_string())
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


pub fn a_library_of_its_tests(manifest: &str, was_at: &Path, crate_types: &[&str], binary: bool) -> Result<String, String> {
    let mut doc: DocumentMut = manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    if doc.get("lib").is_none() {
        doc["lib"] = Item::Table(Table::new());
    }
    let lib = doc["lib"].as_table_mut().ok_or_else(|| format!("{}: `lib` is not a table", was_at.display()))?;
    lib["crate-type"] = toml_edit::value(crate_types.iter().copied().collect::<toml_edit::Array>());
    if binary {
        lib["path"] = toml_edit::value("src/main.rs");
        doc["package"]["autobins"] = toml_edit::value(false);
    }
    let testing: Vec<(String, Item)> = match doc.get("dev-dependencies").and_then(|d| d.as_table_like()) {
        Some(table) => table.iter().map(|(name, item)| (name.to_string(), item.clone())).collect(),
        None => Vec::new(),
    };
    if !testing.is_empty() && doc.get("dependencies").is_none() {
        doc["dependencies"] = Item::Table(Table::new());
    }
    let package = doc.get("package").and_then(|p| p.get("name")).and_then(|n| n.as_str()).unwrap_or_default().to_string();
    for (name, item) in testing {
        if depends_back(&item, was_at, &package) {
            continue;
        }
        if doc["dependencies"].get(&name).is_none() {
            doc["dependencies"][&name] = item;
        }
    }
    Ok(doc.to_string())
}

fn depends_back(item: &Item, was_at: &Path, package: &str) -> bool {
    let Some(path) = item.get("path").and_then(|p| p.as_str()) else { return false };
    let dir = was_at.parent().unwrap_or(was_at).join(path);
    let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) else { return false };
    let Ok(theirs) = text.parse::<DocumentMut>() else { return false };
    let targeted = theirs.get("target").and_then(|t| t.as_table_like()).into_iter().flat_map(|targets| {
        targets.iter().flat_map(|(_, target)| ["dependencies", "build-dependencies"].map(|table| target.get(table)))
    });
    ["dependencies", "build-dependencies"]
        .map(|table| theirs.get(table))
        .into_iter()
        .chain(targeted)
        .flatten()
        .filter_map(|table| table.as_table_like())
        .any(|table| table.iter().any(|(name, dep)| name == package || dep.get("package").and_then(|p| p.as_str()) == Some(package)))
}
