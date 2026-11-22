use std::path::{Path, PathBuf};

use crate::sandbox;
use crate::stage::{self, Stage};
use crate::{read_rust_files, Surface, Visibility};

pub fn run(args: Vec<String>) {
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let outcome = match args.first().map(String::as_str) {
        Some("init") => init(&rest),
        Some("seed") => seed(&rest),
        Some("test") => test(&rest),
        Some("scan") => scan(&rest),
        Some("-h" | "--help" | "help") | None => help(&rest),
        Some(other) => Err(format!("there is no `{other}` to run. `sapling help` lists what there is")),
    };
    if let Err(why) = outcome {
        eprintln!("{why}");
        std::process::exit(1);
    }
}

fn help(args: &[&str]) -> Result<(), String> {
    match args {
        [] => {
            usage();
            Ok(())
        }
        ["-e"] => Err(format!(
            "`sapling help -e` wants a code. The codes are:\n{}",
            crate::codes::listed()
        )),
        ["-e", named] => {
            print!("{}", crate::codes::Code::named(named)?.explain());
            Ok(())
        }
        _ => Err("`sapling help` takes nothing, or `-e <Code>` to explain one".to_string()),
    }
}

fn usage() {
    println!(
        "sapling — tests that carry their own way of being wrong

    sapling init                        set this crate up to hold sapling tests
    sapling seed <path::to::function>   root a seed on a function, and say how to mark tests for it
    sapling test [seed]                 run every test, or only the ones rooted on one seed
    sapling scan <dir> [dir ...]        score a source tree's blast radius on its own
    sapling help -e <Code>              explain a code sapling refused a run with
"
    );
}

fn here() -> Result<PathBuf, String> {
    std::env::current_dir().map_err(|e| format!("there is no working directory to start from: {e}"))
}

fn look(root: &Path) -> Result<Surface, String> {
    let root = root.display().to_string();
    let files = read_rust_files(&[root.as_str()])?;
    Surface::scan(&files)
}

fn init(args: &[&str]) -> Result<(), String> {
    if !args.is_empty() {
        return Err("`sapling init` takes nothing; it opens the plot you are standing in".to_string());
    }
    let at = here()?;
    let stage = Stage::open(&at)?;

    offer_from_plot(&stage)?;
    keep_out_of_git(&stage)?;

    println!();
    println!("the plot   {}", stage.root.display());
    println!("the stage  {}", stage.dir.display());
    println!();
    let planted = stage.planted()?;
    if planted.is_empty() {
        println!("Root your first seed on a function you want tests to grow from:");
        println!();
        println!("    sapling seed <path::to::function>");
    } else {
        println!("Already planted here: {}", planted.iter().map(|p| p.label.clone()).collect::<Vec<_>>().join(", "));
        println!();
        println!("    sapling test");
    }
    Ok(())
}

fn offer_from_plot(stage: &Stage) -> Result<(), String> {
    let at = stage.root.join("Cargo.toml");
    let text = std::fs::read_to_string(&at).map_err(|e| format!("{}: {e}", at.display()))?;

    if crate::manifest::is_workspace(&text) {
        if crate::manifest::workspace_offers_marker(&text) {
            return Ok(());
        }
        let reached = crate::manifest::marker_source();
        let said = format!("{} {}", reached.0, reached.1.as_str().unwrap_or_default());
        let next = crate::manifest::workspace_takes_marker(&text, reached)
            .map_err(|e| format!("{}: {e}", at.display()))?;
        std::fs::write(&at, next).map_err(|e| format!("{}: {e}", at.display()))?;
        println!("the plot offers the marker crate to every member, by {said}");
        return Ok(());
    }

    if crate::manifest::names_marker(&text) {
        return Ok(());
    }
    let reached = crate::manifest::marker_source();
    let said = format!("{} {}", reached.0, reached.1.as_str().unwrap_or_default());
    let next = crate::manifest::take_marker(&text, reached)
        .map_err(|e| format!("{}: {e}", at.display()))?;
    std::fs::write(&at, next).map_err(|e| format!("{}: {e}", at.display()))?;
    println!("`{}` now takes the marker crate, by {said}", sandbox::package_name(&stage.root)?);
    Ok(())
}

fn seed(args: &[&str]) -> Result<(), String> {
    let [path] = args else {
        return Err("name one function to root on, as `sapling seed path::to::function`".to_string());
    };
    let at = here()?;
    let stage = Stage::open(&at)?;
    let surface = look(&stage.root)?;
    let planted = stage::resolve(&surface, path)?;

    if let Some(clash) =
        stage.planted()?.into_iter().find(|p| p.label == planted.label && p.path != planted.path)
    {
        return Err(format!(
            "`{}` is already the seed for `{}`. Two seeds cannot answer to one name — qualify this one differently.",
            clash.label, clash.path
        ));
    }

    let fresh = stage.planted()?.is_empty();
    let note = stage.plant(&planted)?;
    if fresh {
        keep_out_of_git(&stage)?;
    }

    println!("planted `{}` on {}", planted.label, planted.path);
    println!("  its source   {}", planted.source);
    println!("  its note     {}", note.display());
    println!();
    println!("Mark tests that root here, in the source they test:");
    println!();
    println!("    {}", sandbox::GATE);
    println!("    #[{}({})]", stage::MARKER, planted.label);
    println!("    fn what_you_are_claiming() -> Result<(), String> {{ .. }}");
    println!();
    println!("    {}", sandbox::GATE);
    println!("    #[sapling::breaks(what_you_are_claiming)]");
    println!("    fn the_case_that_must_come_out_false() -> Result<(), String> {{ .. }}");
    Ok(())
}

fn keep_out_of_git(stage: &Stage) -> Result<(), String> {
    use std::io::{IsTerminal, Write};

    if !crate::ignore::worth_asking(&stage.dir, &stage.root) {
        crate::ignore::remember_asked(&stage.dir);
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Ok(());
    }

    print!("Keep sapling's notes out of git? This adds `{}` to .gitignore. [y/N] ", crate::ignore::ENTRY);
    let _ = std::io::stdout().flush();
    let mut said = String::new();
    if std::io::stdin().read_line(&mut said).is_err() {
        return Ok(());
    }
    crate::ignore::remember_asked(&stage.dir);
    if !said.trim().eq_ignore_ascii_case("y") {
        println!("Left as it is. Sapling will not ask again.");
        return Ok(());
    }

    let at = stage.root.join(".gitignore");
    let existing = std::fs::read_to_string(&at).unwrap_or_default();
    std::fs::write(&at, crate::ignore::with_sapling(&existing))
        .map_err(|e| format!("{}: {e}", at.display()))?;
    println!("Added `{}` to .gitignore. Sapling will not ask again.", crate::ignore::ENTRY);
    Ok(())
}

fn test(args: &[&str]) -> Result<(), String> {
    let wanted = args.first().copied();
    let at = here()?;
    let stage = Stage::open(&at)?;
    let mut planted = stage.planted()?;
    let root = stage.root.display().to_string();
    let files = read_rust_files(&[root.as_str()])?;
    let known: Vec<String> = planted.iter().map(|p| p.label.clone()).collect();
    let point = match wanted {
        Some(name) if !known.iter().any(|k| k == name) => {
            let packages = crate::ordinary::packages(&files)?;
            Some(crate::ordinary::point(name, &packages).ok_or_else(|| {
                format!(
                    "`{name}` is neither a seed nor a place in the tree. Seeds: {}. Places start with a package: {}, then a module path, or name a source file.",
                    known.join(", "),
                    packages.keys().cloned().collect::<Vec<_>>().join(", ")
                )
            })?)
        }
        _ => None,
    };
    let wanted = wanted.filter(|_| point.is_none());
    let in_reach = |p: &crate::stage::Planted| point.as_ref().is_none_or(|at| at.holds_seed(p));
    if !planted.iter().any(in_reach) {
        if wanted.is_some() {
            return Err(format!(
                "no seeds are planted yet. Root one with `sapling seed path::to::function`, and its note lands in {}",
                stage.dir.display()
            ));
        }
        let passed = ordinary(&stage, &files, &[], point.as_ref())?;
        if !passed {
            std::process::exit(1);
        }
        return Ok(());
    }

    let surface = Surface::scan(&files)?;
    let mut found = crate::extract::find(&files)?;
    let seeded_now = seed_what_tests_name(&stage, &surface, &found, &mut planted)?;
    let aliases = stage::aliases(&planted);
    for one in found.iter_mut() {
        if let crate::extract::Mark::Roots(names) = &mut one.mark {
            for name in names.iter_mut() {
                if let Some(label) = aliases.get(name) {
                    *name = label.clone();
                }
            }
        }
    }
    let chosen: Vec<crate::stage::Planted> = planted
        .iter()
        .filter(|p| in_reach(p) && (wanted.is_none_or(|w| w == p.label) || seeded_now.contains(&p.label)))
        .cloned()
        .collect();
    let chosen_labels: Vec<String> = chosen.iter().map(|p| p.label.clone()).collect();
    let all_labels: Vec<String> = planted.iter().map(|p| p.label.clone()).collect();
    let found = sandbox::in_this_run(&found, &all_labels, &chosen_labels);
    let paired = sandbox::pair(&found, &chosen_labels)?;
    crate::connecting::check(&surface, &found, &planted, &paired)?;
    if paired.is_empty() {
        return Err(crate::codes::refused(
            crate::codes::Code::UnrootedSeed,
            &format!(
                "nothing roots on {} yet. Mark a test `#[{}({})]` in the source it tests.",
                if chosen.len() == 1 { format!("`{}`", chosen[0].label) } else { "any planted seed".to_string() },
                stage::MARKER,
                chosen.first().map(|c| c.label.as_str()).unwrap_or("<seed>")
            ),
            &[],
        ));
    }

    let mut raise: Vec<String> = found.iter().map(|f| f.name.clone()).collect();
    raise.extend(chosen.iter().filter_map(|p| p.path.rsplit("::").next().map(str::to_string)));
    let holding: Vec<std::path::PathBuf> =
        found.iter().map(|f| &f.source).chain(chosen.iter().map(|p| &p.source)).map(std::path::PathBuf::from).collect();
    let box_ = sandbox::build(&stage.root, &raise, &holding)?;
    sandbox::plant_harness(&box_, &stage.root, &chosen, &paired, surface.total_debt())?;

    let carried = match crate::prepare::declared(&stage.dir) {
        Some(said) => {
            println!("running .sapling/prepare: {said}");
            Some(crate::prepare::run(&stage.root, &said).map_err(|why| {
                crate::codes::refused(
                    crate::codes::Code::NotPrepared,
                    "Running .sapling/prepare failed.",
                    &[why],
                )
            })?)
        }
        None => None,
    };

    let built_into = box_.dir.join("target");
    let says = crate::building::declared(&stage.dir);
    if says != crate::building::BY_DEFAULT {
        println!("building with .sapling/build: {says}");
    }
    let built = crate::building::run(
        &says,
        &box_.dir,
        &built_into,
        sandbox::HARNESS,
        carried.as_ref(),
    )
    .map_err(|why| {
        crate::codes::refused(crate::codes::Code::StagedBuild, "The tests did not build.", &[why])
    })?;

    let ran = std::process::Command::new(&built.binary)
        .current_dir(&box_.dir)
        .output()
        .map_err(|e| format!("the built tests would not start: {e}"))?;
    print!("{}", String::from_utf8_lossy(&ran.stdout));
    eprint!("{}", String::from_utf8_lossy(&ran.stderr));

    let verdicts = std::fs::read_to_string(box_.dir.join(crate::session::VERDICTS))
        .unwrap_or_default();
    let session = crate::session::Session::gather(&paired, &verdicts);
    let where_ = stage.dir.join("session");
    session.write(&where_)?;

    let settled = session.settled();
    let total = session.entries.len();
    if settled < total {
        println!();
        println!("{} of {total} settled. The rest are open in {}", settled, where_.display());
    }
    let passed = match wanted {
        Some(_) => true,
        None => {
            let sapling: Vec<String> = found.iter().map(|f| f.name.clone()).collect();
            ordinary(&stage, &files, &sapling, point.as_ref())?
        }
    };
    open_session(&where_, &box_.dir)?;
    if settled < total || !passed {
        std::process::exit(1);
    }
    Ok(())
}

fn ordinary(stage: &Stage, files: &[crate::SourceFile], sapling: &[String], at: Option<&crate::ordinary::Point>) -> Result<bool, String> {
    let scanned = crate::ordinary::find(files, sapling)?;
    let ran = crate::ordinary::run(&stage.root, at)?;
    let tree = crate::ordinary::grouped(&scanned, &ran, sapling);
    println!();
    print!("{}", crate::ordinary::text(&tree));
    let session = stage.dir.join("session");
    for note in [session.join(crate::session::PLOT_NOTE), session.join("as-found").join(crate::session::PLOT_NOTE)] {
        if let Ok(was) = std::fs::read_to_string(&note) {
            std::fs::write(&note, format!("{was}{}", crate::ordinary::markdown(&tree))).map_err(|e| format!("{}: {e}", note.display()))?;
        }
    }
    Ok(crate::ordinary::passed(&tree))
}

fn seed_what_tests_name(
    stage: &Stage,
    surface: &Surface,
    found: &[crate::extract::Found],
    planted: &mut Vec<stage::Planted>,
) -> Result<Vec<String>, String> {
    use std::io::{IsTerminal, Write};

    let claims: Vec<&str> =
        found.iter().filter(|f| !f.roots().is_empty()).map(|f| f.name.as_str()).collect();
    let aliases = stage::aliases(planted);
    let mut unknown: Vec<(&str, &crate::extract::Found)> = Vec::new();
    for one in found {
        for name in one.roots() {
            if !aliases.contains_key(name)
                && !claims.contains(&name.as_str())
                && !unknown.iter().any(|(n, _)| n == name)
            {
                unknown.push((name, one));
            }
        }
    }

    let asking = std::io::stdin().is_terminal() && std::env::var("SAPLING_HEADLESS").is_err();
    let mut seeded = Vec::new();
    let mut left = Vec::new();
    for (name, one) in unknown {
        let at = format!("    {} names `{name}`  {}:{}", one.name, one.source, one.line);
        let found_for = stage::candidates(surface, name);
        if found_for.len() > 1 {
            left.push(at);
            left.push(format!(
                "        `{name}` could be any of {} functions; name one: {}",
                found_for.len(),
                found_for.iter().map(|i| stage::qualified(i)).collect::<Vec<_>>().join(", ")
            ));
            continue;
        }
        let Ok(seed) = stage::resolve(surface, name) else {
            left.push(at);
            left.push(format!("        `{name}` names nothing in the structure"));
            continue;
        };
        let offer = format!(
            "`{name}` has not been seeded; a function exists for `{name}`: would you like to create a seed?"
        );
        if asking {
            print!("{offer} [y/N] ");
            let _ = std::io::stdout().flush();
            let mut said = String::new();
            if std::io::stdin().read_line(&mut said).is_ok() && said.trim().eq_ignore_ascii_case("y") {
                let note = stage.plant(&seed)?;
                println!("planted `{}` on {}  {}", seed.label, seed.path, note.display());
                seeded.push(seed.label.clone());
                planted.push(seed);
                continue;
            }
        }
        left.push(at);
        left.push(format!("        {offer}"));
    }
    if !left.is_empty() {
        return Err(crate::codes::refused(
            crate::codes::Code::NoSuchFunction,
            "A test roots on something that is here. These could not be placed:",
            &left,
        ));
    }
    Ok(seeded)
}

fn open_session(session: &Path, sandbox: &Path) -> Result<(), String> {
    if std::env::var("SAPLING_HEADLESS").is_ok() {
        return Ok(());
    }
    let viewer = match which_viewer() {
        Some(v) => v,
        None => {
            println!("(`sapling-view` is not on the path, so nothing was opened)");
            return Ok(());
        }
    };
    std::process::Command::new(viewer)
        .arg(session)
        .arg(sandbox)
        .status()
        .map_err(|e| format!("the viewer would not start: {e}"))?;
    Ok(())
}

fn which_viewer() -> Option<PathBuf> {
    if let Ok(beside) = std::env::current_exe()
        && let Some(dir) = beside.parent()
    {
        let candidate = dir.join("sapling-view");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let path = std::env::var("PATH").ok()?;
    std::env::split_paths(&path).map(|d| d.join("sapling-view")).find(|c| c.is_file())
}

fn scan(args: &[&str]) -> Result<(), String> {
    if args.is_empty() {
        return Err("name at least one source directory to score".to_string());
    }
    let files = read_rust_files(args)?;
    let surface = Surface::scan(&files)?;

    let reach = surface.reach();
    let mut scored: Vec<(f64, &crate::Item, usize, usize)> = surface
        .items
        .iter()
        .map(|i| {
            let (sites, mods) = match reach.get(&i.key()) {
                Some(r) => (r.sites, r.modules.len()),
                None => (0, 0),
            };
            (i.debt(sites, mods), i, sites, mods)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));

    let tier = |v: Visibility| match v {
        Visibility::File => "file",
        Visibility::Crate => "crate",
        Visibility::Public => "public",
    };

    let mut counts = [0usize; 3];
    let mut debts = [0.0f64; 3];
    for (d, i, _, _) in &scored {
        let k = match i.visibility {
            Visibility::File => 0,
            Visibility::Crate => 1,
            Visibility::Public => 2,
        };
        counts[k] += 1;
        debts[k] += d;
    }

    let n = scored.len();
    let debt: f64 = scored.iter().map(|(d, ..)| d).sum();
    let coverage = crate::score::coverage_score(n);
    let (ladder, top) = crate::score::ladder_score(n);
    println!(
        "{:16} items {:>5}  debt {:>8.0}  coverage {:>7.0}  ladder {:>8.0}  climbs {:>5.2} ({})",
        args.first().copied().unwrap_or_default(),
        n,
        debt,
        coverage,
        ladder,
        if ladder > 0.0 { debt / ladder } else { 0.0 },
        crate::score::depth(top),
    );
    if std::env::var("SAPLING_BRIEF").is_ok() {
        return Ok(());
    }

    println!("\n{:8} {:>7} {:>14}", "tier", "items", "debt");
    for (k, name) in ["file", "crate", "public"].iter().enumerate() {
        println!("{:8} {:>7} {:>14.0}", name, counts[k], debts[k]);
    }
    println!("{:8} {:>7} {:>14.0}", "TOTAL", scored.len(), debts.iter().sum::<f64>());

    let unpaid: Vec<_> = scored
        .iter()
        .filter(|(_, i, s, _)| i.visibility == Visibility::Public && *s == 0)
        .collect();
    println!(
        "\npublic with no owned call site: {} -> {:.0} debt",
        unpaid.len(),
        unpaid.iter().map(|(d, ..)| d).sum::<f64>()
    );

    println!("\nheaviest 12:");
    for (d, i, sites, mods) in scored.iter().take(12) {
        let owner = i.owner.clone().unwrap_or_default();
        let label = if owner.is_empty() { i.name.clone() } else { format!("{owner}::{}", i.name) };
        println!(
            "  {:>9.0}  {:6} {:38} sites={:<4} mods={:<3} shape={:<3} cons={}",
            d,
            tier(i.visibility),
            label,
            sites,
            mods,
            i.shape(),
            i.consequence()
        );
    }
    Ok(())
}
