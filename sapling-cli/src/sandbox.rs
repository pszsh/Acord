use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::extract::Found;
use crate::paths;

pub const HARNESS: &str = "sapling-harness";
pub const GATE: &str = "#[cfg(any())]";
pub const GATES: &[&str] = &["#[cfg(any())]", "#[cfg(test)]"];

const LEAVE: &[&str] = &["target", "node_modules"];

pub struct Sandbox {
    pub dir: PathBuf,
    pub raised: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub package: String,
    pub root: PathBuf,
}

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

pub fn owner_of(source: &str) -> Result<Owner, String> {
    let root = paths::crate_root(Path::new(source))?;
    Ok(Owner { package: package_name(&root)?, root })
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

pub fn raise(text: &str, names: &[String]) -> (String, Vec<String>) {
    let mut out = uncover(text, names);
    let mut raised = Vec::new();
    for name in names {
        let signature = format!("fn {name}(");
        let Some(at) = out.find(&signature) else { continue };
        if out[..at].trim_end().ends_with("pub") {
            continue;
        }
        out.insert_str(at, "pub ");
        raised.push(name.clone());
    }
    (out, raised)
}

fn uncover(text: &str, names: &[String]) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut keep = vec![true; lines.len()];
    for (at, line) in lines.iter().enumerate() {
        if !GATES.contains(&line.trim()) {
            continue;
        }
        let mut ahead = at + 1;
        while ahead < lines.len() && lines[ahead].trim_start().starts_with('#') {
            ahead += 1;
        }
        let Some(signature) = lines.get(ahead) else { continue };
        if names.iter().any(|n| signature.contains(&format!("fn {n}("))) {
            keep[at] = false;
        }
    }
    let mut out: String = lines
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|(l, _)| *l)
        .collect::<Vec<_>>()
        .join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub fn build(plot: &Path, names: &[String]) -> Result<Sandbox, String> {
    let plot_manifest = std::fs::read_to_string(plot.join("Cargo.toml")).unwrap_or_default();
    let marker = crate::manifest::plot_marker(&plot_manifest);
    let named = plot.file_name().and_then(|n| n.to_str()).unwrap_or("plot");
    let dir = paths::cache_dir(plot)?.join(named);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;

    let mut raised = Vec::new();
    copy_plot(plot, &dir, names, marker.as_ref(), &mut raised)?;
    crate::manifest::root_takes_harness(&dir.join("Cargo.toml"), HARNESS)?;
    Ok(Sandbox { dir, raised })
}

fn copy_plot(
    from: &Path,
    to: &Path,
    names: &[String],
    marker: Option<&(String, toml_edit::Value)>,
    raised: &mut Vec<String>,
) -> Result<(), String> {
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
            copy_plot(&at, &landing, names, marker, raised)?;
            continue;
        }
        if name == "Cargo.toml" {
            let text =
                std::fs::read_to_string(&at).map_err(|e| format!("{}: {e}", at.display()))?;
            let was_at = at.parent().unwrap_or(from);
            std::fs::write(&landing, crate::manifest::stage_member(&text, was_at, marker)?)
                .map_err(|e| format!("{}: {e}", landing.display()))?;
            continue;
        }
        if at.extension().and_then(|e| e.to_str()) != Some("rs") {
            std::fs::copy(&at, &landing).map_err(|e| format!("{}: {e}", at.display()))?;
            continue;
        }
        let text = std::fs::read_to_string(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        let (text, mut lifted) = raise(&text, names);
        raised.append(&mut lifted);
        std::fs::write(&landing, text).map_err(|e| format!("{}: {e}", landing.display()))?;
    }
    Ok(())
}

pub struct Paired<'a> {
    pub claim: &'a Found,
    pub breaks: Vec<&'a Found>,
    pub seeds: Vec<String>,
}

pub fn pair<'a>(found: &'a [Found], known: &[String]) -> Result<Vec<Paired<'a>>, String> {
    let mut out = Vec::new();
    let mut unpaired = Vec::new();
    let mut uncarried = Vec::new();
    for claim in found.iter().filter(|f| !f.roots().is_empty()) {
        let reachable = |r: &String| {
            known.contains(r) || found.iter().any(|f| f.name == *r && !f.roots().is_empty())
        };
        let seeds: Vec<String> = claim.roots().iter().filter(|r| reachable(r)).cloned().collect();
        if seeds.is_empty() {
            continue;
        }
        let breaks: Vec<&Found> =
            found.iter().filter(|f| f.breaks() == Some(claim.name.as_str())).collect();
        match breaks.len() {
            0 => unpaired.push(format!("    {}  {}:{}", claim.name, claim.source, claim.line)),
            held if held < seeds.len() => uncarried.push(format!(
                "    {} joins {} and carries {held}  {}:{}",
                claim.name, seeds.len(), claim.source, claim.line
            )),
            _ => out.push(Paired { claim, breaks, seeds }),
        }
    }
    if !unpaired.is_empty() {
        return Err(crate::codes::refused(
            crate::codes::Code::BreakingCase,
            "A breaking case is required. A function which cannot break is not a function.",
            &unpaired,
        ));
    }

    if !uncarried.is_empty() {
        return Err(crate::codes::refused(
            crate::codes::Code::BreakingCase,
            "A breaking case is required. A join carries one for every growth it joins.",
            &uncarried,
        ));
    }

    let mut unclaimed = Vec::new();
    for breaking in found.iter() {
        let Some(claimed) = breaking.breaks() else { continue };
        if !found.iter().any(|f| f.name == claimed && !f.roots().is_empty()) {
            unclaimed.push(format!(
                "    {} breaks `{}`  {}:{}",
                breaking.name, claimed, breaking.source, breaking.line
            ));
        }
    }
    if !unclaimed.is_empty() {
        return Err(crate::codes::refused(
            crate::codes::Code::BreakingCase,
            "A breaking case is required. A function which cannot break is not a function.",
            &unclaimed,
        ));
    }

    Ok(out)
}

pub fn plant_harness(
    sandbox: &Sandbox,
    plot: &Path,
    seeds: &[crate::stage::Planted],
    paired: &[Paired<'_>],
    debt: f64,
) -> Result<(), String> {
    let dir = sandbox.dir.join(HARNESS);
    std::fs::create_dir_all(dir.join("src")).map_err(|e| format!("{}: {e}", dir.display()))?;

    let mut reached: BTreeMap<String, PathBuf> = BTreeMap::new();
    for source in seeds
        .iter()
        .map(|s| &s.source)
        .chain(paired.iter().map(|p| &p.claim.source))
        .chain(paired.iter().flat_map(|p| p.breaks.iter().map(|b| &b.source)))
    {
        let owner = owner_of(source)?;
        reached.insert(owner.package.clone(), owner.root);
    }

    let mut manifest = String::from(
        "[package]\nname = \"sapling-harness\"\nversion = \"0.0.0\"\nedition = \"2021\"\npublish = false\n\n[dependencies]\n",
    );
    for (package, root) in &reached {
        let under = root.strip_prefix(plot).unwrap_or(Path::new(""));
        let at = if under.as_os_str().is_empty() {
            "..".to_string()
        } else {
            format!("../{}", under.display())
        };
        manifest.push_str(&format!("{package} = {{ path = \"{at}\" }}\n"));
    }
    std::fs::write(dir.join("Cargo.toml"), manifest)
        .map_err(|e| format!("{}: {e}", dir.display()))?;

    for (name, body) in runner_sources() {
        std::fs::write(dir.join("src").join(name), body)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(dir.join("src").join("main.rs"), main_rs(seeds, paired, debt)?)
        .map_err(|e| format!("{}: {e}", dir.display()))
}

pub struct Placed<'a> {
    pub nodes: BTreeSet<&'a str>,
    pub growths: BTreeSet<&'a str>,
    pub unplaced: BTreeSet<&'a str>,
}

impl Placed<'_> {
    pub fn nowhere(&self, names: &[String]) -> Vec<String> {
        names
            .iter()
            .filter(|n| {
                let n = n.as_str();
                !self.nodes.contains(n) && !self.growths.contains(n) && !self.unplaced.contains(n)
            })
            .cloned()
            .collect()
    }
}

fn reach(source: &str, name: &str) -> Result<String, String> {
    let owner = owner_of(source)?;
    let module = module_of(&owner.root, source).unwrap_or_default();
    let krate = owner.package.replace('-', "_");
    Ok(if module.is_empty() {
        format!("{krate}::{name}")
    } else {
        format!("{krate}::{module}::{name}")
    })
}

fn main_rs(
    seeds: &[crate::stage::Planted],
    paired: &[Paired<'_>],
    debt: f64,
) -> Result<String, String> {
    let mut out = String::new();
    out.push_str("mod score;\nmod structure;\nmod run;\n\n");

    for seed in seeds {
        let krate = owner_of(&seed.source)?.package.replace('-', "_");
        out.push_str(&format!("const _: () = {{ let _ = {krate}::{}; }};\n", seed.within));
    }

    out.push_str("\nfn main() {\n    let mut tests = structure::Tests::new();\n");
    for seed in seeds {
        out.push_str(&format!("    let seed_{} = tests.root(\"{}\");\n", seed.label, seed.path));
    }
    let mut node_of: BTreeMap<&str, String> = BTreeMap::new();
    let mut growth_of: BTreeMap<&str, String> = BTreeMap::new();
    for seed in seeds {
        node_of.insert(seed.label.as_str(), format!("seed_{}", seed.label));
    }

    let mut waiting: Vec<&Paired> = paired.iter().collect();
    loop {
        let hosting: BTreeSet<&str> =
            waiting.iter().filter(|o| o.seeds.len() == 1).map(|o| o.seeds[0].as_str()).collect();
        let mut stalled = Vec::new();
        let mut moved = false;
        for one in waiting {
            let named = &one.seeds;
            if named.len() == 1 {
                let on = named[0].as_str();
                let Some(grows) = node_of.get(on).or_else(|| growth_of.get(on)).cloned() else {
                    stalled.push(one);
                    continue;
                };
                let claim = reach(&one.claim.source, &one.claim.name)?;
                let breaks = reach(&one.breaks[0].source, &one.breaks[0].name)?;
                out.push_str(&format!(
                    "    let grown_{} = tests.grow({grows}, \"{}\", {claim}, {breaks});\n",
                    one.claim.name, one.claim.name
                ));
                growth_of.insert(one.claim.name.as_str(), format!("grown_{}", one.claim.name));
                moved = true;
                continue;
            }
            let items: Option<Vec<String>> = named
                .iter()
                .map(|n| {
                    let n = n.as_str();
                    if let Some(grown) = growth_of.get(n) {
                        return Some(format!("{grown}.into()"));
                    }
                    node_of
                        .get(n)
                        .filter(|_| !hosting.contains(n))
                        .map(|node| format!("{node}.into()"))
                })
                .collect();
            let Some(items) = items else {
                stalled.push(one);
                continue;
            };
            let claim = reach(&one.claim.source, &one.claim.name)?;
            let mut failing = Vec::new();
            for b in one.breaks.iter().take(named.len()) {
                failing.push(reach(&b.source, &b.name)?);
            }
            out.push_str(&format!(
                "    let made_{} = tests.join(\"{}\", &[{}], {claim}, &[{}]);\n",
                one.claim.name,
                one.claim.name,
                items.join(", "),
                failing.join(", ")
            ));
            node_of.insert(one.claim.name.as_str(), format!("made_{}", one.claim.name));
            moved = true;
        }
        waiting = stalled;
        if !moved {
            break;
        }
    }

    if !waiting.is_empty() {
        let placed = Placed {
            nodes: node_of.keys().copied().collect(),
            growths: growth_of.keys().copied().collect(),
            unplaced: waiting.iter().map(|one| one.claim.name.as_str()).collect(),
        };
        let mut told = Vec::new();
        let mut waits = Vec::new();
        for one in &waiting {
            let wrong = placed.nowhere(&one.seeds);
            if wrong.is_empty() {
                waits.push(one.claim.name.as_str());
                continue;
            }
            told.push(format!(
                "    {} names `{}`  {}:{}",
                one.claim.name,
                one.seeds.join("`, `"),
                one.claim.source,
                one.claim.line
            ));
            told.extend(wrong.into_iter().map(|name| format!("        `{name}` names nothing in the structure")));
        }
        if !waits.is_empty() {
            told.push(match told.is_empty() {
                true => format!("    These name each other in a circle: {}", waits.join(", ")),
                false => format!("    These wait on the ones above: {}", waits.join(", ")),
            });
        }
        return Err(crate::codes::refused(
            crate::codes::Code::NoSuchFunction,
            "A test roots on something that is here. These could not be placed:",
            &told,
        ));
    }

    out.push_str(&format!(
        r#"
    let report = run::run(&tests);
    print!("{{}}", run::render(&tests, &report, {debt:.6}));

    let mut settled = String::new();
    for (step, verdict) in &report.steps {{
        let named = match step {{
            structure::Step::Growth(g) => tests.growths[*g].name,
            structure::Step::Connector(c) => tests.connectors[*c].name,
        }};
        {{
            settled.push_str(&format!(
                "{{}}\t{{}}\t{{}}\n",
                named,
                verdict.label(),
                verdict.why()
            ));
        }}
    }}
    let _ = std::fs::write("{}", settled);

    if !report.ok() {{
        std::process::exit(1);
    }}
}}
"#,
        crate::session::VERDICTS
    ));
    Ok(out)
}

fn runner_sources() -> Vec<(&'static str, &'static str)> {
    vec![
        ("structure.rs", include_str!("structure.rs")),
        ("run.rs", include_str!("run.rs")),
        ("score.rs", include_str!("score.rs")),
    ]
}
