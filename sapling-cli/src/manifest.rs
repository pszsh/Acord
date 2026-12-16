use std::path::Path;

use toml_edit::{DocumentMut, Item, Table};

pub fn stage_member(manifest: &str, was_at: &Path, plot: &Path) -> Result<String, String> {
    let mut doc: DocumentMut =
        manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
        absolute_paths(&mut doc, table, was_at, plot);
    }
    Ok(doc.to_string())
}

fn staged_with(dependency: &Path, plot: &Path) -> bool {
    match (dependency.canonicalize(), plot.canonicalize()) {
        (Ok(dependency), Ok(plot)) => dependency.starts_with(plot),
        _ => false,
    }
}

pub fn staged_dependency(inside: bool) -> Result<String, String> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let scratch = std::env::temp_dir().join(format!("sapling-staged-{}-{next}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let plot = scratch.join("plot");
    for package in [plot.join("member"), plot.join("sibling"), scratch.join("outside")] {
        std::fs::create_dir_all(&package).map_err(|e| format!("{}: {e}", package.display()))?;
        std::fs::write(package.join("Cargo.toml"), "[package]\nname = \"package\"\nversion = \"0.1.0\"\n")
            .map_err(|e| format!("{}: {e}", package.display()))?;
    }
    let path = if inside { "../sibling" } else { "../../outside" };
    let member = format!("[package]\nname = \"member\"\nversion = \"0.1.0\"\n\n[dependencies]\nfriend = {{ path = \"{path}\" }}\n");
    let staged = stage_member(&member, &plot.join("member"), &plot);
    let _ = std::fs::remove_dir_all(&scratch);
    let doc: DocumentMut = staged?.parse().map_err(|e| format!("the staged manifest: {e}"))?;
    let written = doc["dependencies"]["friend"].get("path").and_then(|p| p.as_str()).ok_or("the staged manifest lost the path")?;
    Ok(if Path::new(written).is_absolute() { "absolute" } else { "relative" }.to_string())
}

fn build_identifier(stage: &str) -> String {
    stage.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect()
}

pub fn unwinding(manifest: &str, was_at: &Path) -> Result<String, String> {
    let mut doc: DocumentMut = manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    for name in ["dev", "release"] {
        if let Some(profile) = doc.get_mut("profile").and_then(|p| p.get_mut(name)).and_then(Item::as_table_mut)
            && profile.contains_key("panic")
        {
            profile["panic"] = toml_edit::value("unwind");
        }
    }
    Ok(doc.to_string())
}

fn absolute_paths(doc: &mut DocumentMut, table: &str, was_at: &Path, plot: &Path) {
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
        let dependency = was_at.join(&here);
        if staged_with(&dependency, plot) {
            continue;
        }
        let absolute = dependency.canonicalize().unwrap_or(dependency);
        doc[table][&name]["path"] = toml_edit::value(absolute.display().to_string());
    }
}


pub const LOADERS: &str = ".sapling-load";

pub fn loader_name(stage: &str, package: &str) -> String {
    format!("sapling-{}-{package}", build_identifier(stage))
}

pub fn loader(name: &str, crate_name: &str, tested: &[(String, String)], feature: &str) -> (String, String) {
    let mut doc = DocumentMut::new();
    doc["package"] = Item::Table(Table::new());
    doc["package"]["name"] = toml_edit::value(name);
    doc["package"]["version"] = toml_edit::value("0.0.0");
    doc["package"]["edition"] = toml_edit::value("2024");
    doc["package"]["publish"] = toml_edit::value(false);
    doc["lib"] = Item::Table(Table::new());
    doc["lib"]["path"] = toml_edit::value("lib.rs");
    doc["lib"]["crate-type"] = toml_edit::value(["cdylib"].into_iter().collect::<toml_edit::Array>());
    doc["dependencies"] = Item::Table(Table::new());
    for (package, path) in tested {
        doc["dependencies"][package.as_str()]["path"] = toml_edit::value(path.as_str());
        doc["dependencies"][package.as_str()]["features"] = toml_edit::value([feature].into_iter().collect::<toml_edit::Array>());
    }
    (doc.to_string(), format!("pub use {crate_name};\n"))
}

pub fn stage_feature(stage: &str) -> String {
    format!("__sapling_{}", build_identifier(stage))
}

pub fn with_feature(manifest: &str, was_at: &Path, feature: &str) -> Result<String, String> {
    let mut doc: DocumentMut = manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    if doc.get("features").is_none() {
        doc["features"] = Item::Table(Table::new());
    }
    let features = doc["features"].as_table_mut().ok_or_else(|| format!("{}: `features` is not a table", was_at.display()))?;
    features[feature] = toml_edit::value(toml_edit::Array::new());
    Ok(doc.to_string())
}

pub fn with_member(manifest: &str, was_at: &Path, member: &str) -> Result<String, String> {
    let mut doc: DocumentMut = manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    if doc.get("workspace").is_none() {
        doc["workspace"] = Item::Table(Table::new());
    }
    let workspace = doc["workspace"].as_table_mut().ok_or_else(|| format!("{}: `workspace` is not a table", was_at.display()))?;
    if workspace.get("members").is_none() {
        workspace["members"] = toml_edit::value(toml_edit::Array::new());
    }
    let members = workspace["members"].as_array_mut().ok_or_else(|| format!("{}: `workspace.members` is not a list", was_at.display()))?;
    if !members.iter().any(|m| m.as_str() == Some(member)) {
        members.push(member);
    }
    Ok(doc.to_string())
}

pub fn a_library_of_its_tests(manifest: &str, was_at: &Path, binary: bool) -> Result<String, String> {
    let mut doc: DocumentMut = manifest.parse().map_err(|e| format!("{}: {e}", was_at.display()))?;
    if doc.get("lib").is_none() {
        doc["lib"] = Item::Table(Table::new());
    }
    let lib = doc["lib"].as_table_mut().ok_or_else(|| format!("{}: `lib` is not a table", was_at.display()))?;
    lib["crate-type"] = toml_edit::value(["rlib"].into_iter().collect::<toml_edit::Array>());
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
