use std::path::{Path, PathBuf};

use crate::paths;
use crate::surface::{Item, Surface};

pub const MARKER: &str = "sapling::seed";


#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planted {
    pub label: String,
    pub path: String,
    pub within: String,
    pub source: String,
}

impl Planted {
    pub fn note(&self) -> String {
        format!(
            "# {}\n\nseed: `{}`\nwithin: `{}`\nsource: `{}`\n\nTests that root here are marked `#[{}({})]` in the source they test.\n",
            self.label, self.path, self.within, self.source, MARKER, self.label
        )
    }

    pub fn read(label: &str, text: &str) -> Result<Planted, String> {
        let field = |name: &str| -> Result<String, String> {
            text.lines()
                .find_map(|l| {
                    l.trim()
                        .strip_prefix(&format!("{name}: `"))?
                        .strip_suffix('`')
                        .map(str::to_string)
                })
                .ok_or_else(|| format!("{label}: its note carries no `{name}` line"))
        };
        Ok(Planted {
            label: label.to_string(),
            path: field("seed")?,
            within: field("within")?,
            source: field("source")?,
        })
    }
}

pub fn within(item: &Item) -> Result<String, String> {
    let file = item.owner_module.as_deref().unwrap_or(&item.module);
    let root = paths::crate_root(Path::new(file))?;
    let module = crate::sandbox::module_of(&root, file).unwrap_or_default();
    let mut parts: Vec<&str> = Vec::new();
    if !module.is_empty() {
        parts.push(&module);
    }
    if let Some(owner) = &item.owner {
        parts.push(owner);
    }
    parts.push(&item.name);
    Ok(parts.join("::"))
}

pub struct Stage {
    pub dir: PathBuf,
    pub root: PathBuf,
}

impl Stage {
    pub fn open(from: &Path) -> Result<Stage, String> {
        let root = paths::project_root(from)?;
        let dir = paths::stage_dir(from)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Stage { dir, root })
    }

    pub fn plant(&self, seed: &Planted) -> Result<PathBuf, String> {
        let at = self.dir.join(format!("{}.md", seed.label));
        std::fs::write(&at, seed.note()).map_err(|e| format!("{}: {e}", at.display()))?;
        Ok(at)
    }

    pub fn planted(&self) -> Result<Vec<Planted>, String> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for entry in entries {
            let at = entry.map_err(|e| e.to_string())?.path();
            if at.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Some(label) = at.file_stem().and_then(|s| s.to_str()) else { continue };
            let text = std::fs::read_to_string(&at).map_err(|e| format!("{}: {e}", at.display()))?;
            out.push(Planted::read(label, &text)?);
        }
        out.sort_by(|a, b| a.label.cmp(&b.label));
        Ok(out)
    }
}

pub fn aliases(planted: &[Planted]) -> std::collections::BTreeMap<String, String> {
    let mut seen: std::collections::BTreeMap<String, Option<String>> = std::collections::BTreeMap::new();
    for seed in planted {
        for alias in [&seed.label, &seed.path, &seed.within] {
            seen.entry(alias.clone())
                .and_modify(|held| {
                    if held.as_deref() != Some(seed.label.as_str()) {
                        *held = None;
                    }
                })
                .or_insert_with(|| Some(seed.label.clone()));
        }
    }
    seen.into_iter().filter_map(|(alias, label)| label.map(|l| (alias, l))).collect()
}

pub fn candidates<'a>(surface: &'a Surface, path: &str) -> Vec<&'a Item> {
    let asked: Vec<&str> =
        path.split("::").map(str::trim).filter(|s| !s.is_empty() && *s != "crate").collect();
    let Some((name, above)) = asked.split_last() else {
        return Vec::new();
    };
    surface
        .items
        .iter()
        .filter(|i| i.name == *name)
        .filter(|i| above.iter().all(|seg| owns(i, seg)))
        .collect()
}

pub fn resolve(surface: &Surface, path: &str) -> Result<Planted, String> {
    let asked: Vec<&str> =
        path.split("::").map(str::trim).filter(|s| !s.is_empty() && *s != "crate").collect();
    if asked.is_empty() {
        return Err("name a function, such as `surface::Surface::scan`".to_string());
    }
    let hits = candidates(surface, path);

    match hits.as_slice() {
        [] => Err(crate::codes::refused(
            crate::codes::Code::NoSuchFunction,
            &format!("`{path}` names no function this project implements."),
            &[],
        )),
        [one] => Ok(Planted {
            label: one.name.clone(),
            path: asked.join("::"),
            within: within(one)?,
            source: one.module.clone(),
        }),
        many => Err(crate::codes::refused(
            crate::codes::Code::AmbiguousSeed,
            &format!("`{path}` names {} functions. Say which:", many.len()),
            &many.iter().map(|i| format!("    {}", qualified(i))).collect::<Vec<_>>(),
        )),
    }
}

fn owns(item: &Item, segment: &str) -> bool {
    if item.owner.as_deref() == Some(segment) {
        return true;
    }
    let file = format!("{segment}.rs");
    Path::new(&item.module)
        .components()
        .any(|c| c.as_os_str().to_str().is_some_and(|s| s == segment || s == file))
}

pub fn qualified(item: &Item) -> String {
    let stem = Path::new(&item.module).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    match &item.owner {
        Some(owner) => format!("{stem}::{owner}::{}", item.name),
        None => format!("{stem}::{}", item.name),
    }
}

fn method_path(owner_declared_in: Option<&str>) -> Result<String, String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let file = |name: &str| src.join(name).display().to_string();
    let method = Item {
        name: "sealed".to_string(),
        owner: Some("Sandbox".to_string()),
        module: file("cli.rs"),
        owner_module: owner_declared_in.map(file),
        visibility: crate::surface::Visibility::File,
        params: 1,
        type_params: 0,
        takes_mut: false,
        is_unsafe: false,
        fallible: false,
        signature: crate::surface::Signature::default(),
        room_after: 0,
    };
    within(&method)
}

fn reached_through_sandbox(owner_declared_in: Option<&str>) -> Result<(), String> {
    let got = method_path(owner_declared_in);
    match got == Ok("sandbox::Sandbox::sealed".to_string()) {
        true => Ok(()),
        false => Err(format!("a method on Sandbox impl'd in cli.rs: got {got:?}, wanted sandbox::Sandbox::sealed")),
    }
}

#[sapling::seed(stage::within)]
fn a_method_is_reached_through_the_module_that_declares_its_type() -> Result<(), String> {
    reached_through_sandbox(Some("sandbox.rs"))
}

#[sapling::breaks(a_method_is_reached_through_the_module_that_declares_its_type)]
fn a_method_whose_type_is_declared_nowhere_known_stays_in_its_impls_module() -> Result<(), String> {
    reached_through_sandbox(None)
}
