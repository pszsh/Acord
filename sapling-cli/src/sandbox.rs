use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::extract::{Found, Mark};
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
        if raise_declared(&mut out, "fn", name) == Some(true) {
            raised.push(name.clone());
        }
    }
    let named: BTreeSet<String> = names.iter().flat_map(|name| signature_types(&out, name)).collect();
    for name in named {
        if raise_type(&mut out, &name) {
            raised.push(name);
        }
    }
    (out, raised)
}

fn signature_types(text: &str, name: &str) -> Vec<String> {
    let Some(at) = text.find(&format!("fn {name}(")) else { return Vec::new() };
    let rest = &text[at..];
    let signature = &rest[..rest.find(['{', ';']).unwrap_or(rest.len())];
    signature
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| word.starts_with(|c: char| c.is_ascii_uppercase()))
        .map(str::to_string)
        .collect()
}

fn raise_type(text: &mut String, name: &str) -> bool {
    ["struct", "enum", "type"].iter().find_map(|keyword| raise_declared(text, keyword, name)).unwrap_or(false)
}

fn raise_declared(text: &mut String, keyword: &str, name: &str) -> Option<bool> {
    let declaration = format!("{keyword} {name}");
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let at = text.match_indices(&declaration).map(|(at, _)| at).find(|&at| {
        let after = text[at + declaration.len()..].chars().next();
        let before = text[..at].chars().next_back();
        !after.is_some_and(word) && !before.is_some_and(word)
    })?;
    let before = text[..at].trim_end();
    if before.ends_with("pub") {
        return Some(false);
    }
    if before.ends_with(')') && let Some(open) = before.rfind("pub(") {
        text.replace_range(open..at, "pub ");
        return Some(true);
    }
    text.insert_str(at, "pub ");
    Some(true)
}

pub fn open_path(text: &str, file: &Path, holding: &[PathBuf]) -> (String, Vec<String>) {
    let mut out = text.to_string();
    let opened = modules_toward(file, holding).into_iter().filter(|name| raise_declared(&mut out, "mod", name) == Some(true)).collect();
    (out, opened)
}

fn modules_toward(file: &Path, holding: &[PathBuf]) -> BTreeSet<String> {
    let Some(dir) = module_dir(file) else { return BTreeSet::new() };
    holding
        .iter()
        .filter_map(|held| {
            let first = held.strip_prefix(&dir).ok()?.components().next()?;
            let name = first.as_os_str().to_str()?;
            Some(name.strip_suffix(".rs").unwrap_or(name).to_string())
        })
        .collect()
}

fn module_dir(file: &Path) -> Option<PathBuf> {
    match file.file_stem()?.to_str()? {
        "lib" | "main" | "mod" => file.parent().map(Path::to_path_buf),
        _ => Some(file.with_extension("")),
    }
}

#[sapling::seed(sandbox::open_path)]
fn staging_opens_each_module_on_the_way_to_a_test() -> Result<(), String> {
    opened_toward("src/interp/bits.rs")
}

#[sapling::breaks(staging_opens_each_module_on_the_way_to_a_test)]
fn a_module_off_the_way_to_any_test_stays_closed() -> Result<(), String> {
    opened_toward("src/other/bits.rs")
}

fn opened_toward(test_file: &str) -> Result<(), String> {
    let text = "pub(crate) mod interp;\nmod other_place;\n";
    let got = open_path(text, Path::new("/plot/src/lib.rs"), &[Path::new("/plot").join(test_file)]);
    let wanted = ("pub mod interp;\nmod other_place;\n".to_string(), vec!["interp".to_string()]);
    match got == wanted {
        true => Ok(()),
        false => Err(format!("staging src/lib.rs toward {test_file}: got {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(sandbox::raise)]
fn raising_a_function_raises_the_private_types_its_signature_names() -> Result<(), String> {
    raised_with_its_types("struct SampleKnot {}\nfn sample_kneaded(knots: &[SampleKnot]) {}\n")
}

#[sapling::breaks(raising_a_function_raises_the_private_types_its_signature_names)]
fn a_type_the_signature_does_not_name_stays_private() -> Result<(), String> {
    raised_with_its_types("struct SampleKnot {}\nfn sample_kneaded() {}\n")
}

#[sapling::seed(sandbox::raise)]
fn raising_a_crate_visible_function_makes_it_plainly_public() -> Result<(), String> {
    raised_alone("pub(crate) fn sample_kneaded() {}\n")
}

#[sapling::breaks(raising_a_crate_visible_function_makes_it_plainly_public)]
fn a_function_already_public_is_not_raised_again() -> Result<(), String> {
    raised_alone("pub fn sample_kneaded() {}\n")
}

fn raised_alone(text: &str) -> Result<(), String> {
    let got = raise(text, &["sample_kneaded".to_string()]);
    let wanted = ("pub fn sample_kneaded() {}\n".to_string(), vec!["sample_kneaded".to_string()]);
    match got == wanted {
        true => Ok(()),
        false => Err(format!("raising sample_kneaded in {text:?}: got {got:?}, wanted {wanted:?}")),
    }
}

fn raised_with_its_types(text: &str) -> Result<(), String> {
    let (got, lifted) = raise(text, &["sample_kneaded".to_string()]);
    let wanted = text.replacen("struct", "pub struct", 1).replacen("fn sample_kneaded", "pub fn sample_kneaded", 1);
    if (got.as_str(), lifted.as_slice()) == (wanted.as_str(), ["sample_kneaded".to_string(), "SampleKnot".to_string()].as_slice()) {
        return Ok(());
    }
    Err(format!("raising sample_kneaded in {text:?}: got {got:?} raising {lifted:?}, wanted {wanted:?} raising sample_kneaded and SampleKnot"))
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

pub fn build(plot: &Path, names: &[String], holding: &[PathBuf]) -> Result<Sandbox, String> {
    let plot_manifest = std::fs::read_to_string(plot.join("Cargo.toml")).unwrap_or_default();
    let marker = crate::manifest::plot_marker(&plot_manifest);
    let named = plot.file_name().and_then(|n| n.to_str()).unwrap_or("plot");
    let dir = paths::cache_dir(plot)?.join(named);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;

    let mut raised = Vec::new();
    copy_plot(plot, &dir, names, holding, marker.as_ref(), &mut raised)?;
    crate::manifest::root_takes_harness(&dir.join("Cargo.toml"), HARNESS)?;
    Ok(Sandbox { dir, raised })
}

fn copy_plot(
    from: &Path,
    to: &Path,
    names: &[String],
    holding: &[PathBuf],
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
            copy_plot(&at, &landing, names, holding, marker, raised)?;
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
        let (text, mut opened) = open_path(&text, &at, holding);
        raised.append(&mut opened);
        std::fs::write(&landing, text).map_err(|e| format!("{}: {e}", landing.display()))?;
    }
    Ok(())
}

pub fn in_this_run(found: &[Found], planted: &[String], chosen: &[String]) -> Vec<Found> {
    let grounds = grounds(found, planted);
    let elsewhere = |name: &str| grounds.get(name).is_some_and(|g| !g.is_empty() && g.iter().all(|label| !chosen.contains(label)));
    found
        .iter()
        .filter(|f| match f.breaks() {
            Some(claim) => !elsewhere(claim),
            None => !elsewhere(&f.name),
        })
        .cloned()
        .collect()
}

fn grounds(found: &[Found], planted: &[String]) -> BTreeMap<String, BTreeSet<String>> {
    let mut grounds: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    loop {
        let mut grew = false;
        for test in found.iter().filter(|f| !f.roots().is_empty()) {
            let reached: BTreeSet<String> = test
                .roots()
                .iter()
                .flat_map(|root| match planted.contains(root) {
                    true => BTreeSet::from([root.clone()]),
                    false => grounds.get(root).cloned().unwrap_or_default(),
                })
                .collect();
            let held = grounds.entry(test.name.clone()).or_default();
            if !reached.is_subset(held) {
                held.extend(reached);
                grew = true;
            }
        }
        if !grew {
            return grounds;
        }
    }
}

#[sapling::seed(sandbox::in_this_run)]
fn a_run_of_one_seed_leaves_out_every_test_grown_from_another_seed() -> Result<(), String> {
    kept_when_running("widen")
}

#[sapling::breaks(a_run_of_one_seed_leaves_out_every_test_grown_from_another_seed)]
fn a_run_of_the_other_seed_keeps_its_tests() -> Result<(), String> {
    kept_when_running("shade")
}

fn kept_when_running(chosen: &str) -> Result<(), String> {
    let test = |name: &str, mark: Mark| Found { name: name.to_string(), mark, source: String::new(), line: 1, text: String::new() };
    let found = [
        test("widens", Mark::Roots(vec!["widen".to_string()])),
        test("shades", Mark::Roots(vec!["shade".to_string()])),
        test("shades_twice", Mark::Roots(vec!["shades".to_string()])),
        test("shades_once", Mark::Breaks("shades_twice".to_string())),
    ];
    let planted = ["widen".to_string(), "shade".to_string()];
    let kept: Vec<String> = in_this_run(&found, &planted, &[chosen.to_string()]).into_iter().map(|f| f.name).collect();
    let wanted = ["widens"];
    match kept == wanted {
        true => Ok(()),
        false => Err(format!("running {chosen}: kept {kept:?}, wanted {wanted:?}")),
    }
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
    std::fs::write(dir.join("src").join("lib.rs"), "pub mod score;\npub mod structure;\npub mod run;\n")
        .map_err(|e| format!("{}: {e}", dir.display()))?;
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

pub fn without_generics(path: &str) -> String {
    let mut depth = 0usize;
    path.chars()
        .filter(|&c| {
            match c {
                '<' => depth += 1,
                '>' => depth = depth.saturating_sub(1),
                _ => return depth == 0,
            }
            false
        })
        .collect()
}

#[sapling::seed(sandbox::without_generics)]
fn a_method_of_a_generic_type_is_named_without_its_parameters() -> Result<(), String> {
    named_plainly("define::Checker<'f, '_>::select", "a method of Checker<'f, '_>")
}

#[sapling::breaks(a_method_of_a_generic_type_is_named_without_its_parameters)]
fn a_nested_parameter_list_must_close_before_the_name_resumes() -> Result<(), String> {
    named_plainly("define::Checker<Vec<u8>::select", "a parameter list left open")
}

fn named_plainly(path: &str, what: &str) -> Result<(), String> {
    let got = without_generics(path);
    match got == "define::Checker::select" {
        true => Ok(()),
        false => Err(format!("{what}: got {got:?}, wanted \"define::Checker::select\"")),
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
    out.push_str("use sapling_harness::{run, structure};\n\n");

    for seed in seeds {
        let krate = owner_of(&seed.source)?.package.replace('-', "_");
        out.push_str(&format!("const _: () = {{ let _ = {krate}::{}; }};\n", without_generics(&seed.within)));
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

    let grown_on: BTreeSet<&str> = paired.iter().flat_map(|p| p.seeds.iter().map(String::as_str)).collect();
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
                let named = if grown_on.contains(one.claim.name.as_str()) { format!("let grown_{} = ", one.claim.name) } else { String::new() };
                out.push_str(&format!("    {named}tests.grow({grows}, \"{}\", {claim}, {breaks});\n", one.claim.name));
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
