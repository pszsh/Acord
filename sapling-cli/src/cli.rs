use std::path::{Path, PathBuf};

use crate::stage::{self, Stage};
use crate::{read_rust_files, Surface, Visibility};

pub fn run(args: Vec<String>) {
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let outcome = match args.first().map(String::as_str) {
        Some("init") => init(&rest),
        Some("seed") => seed(&rest),
        Some("test") => test(&rest),
        Some("scan") => scan(&rest),
        Some("marks") => marks(&rest),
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

    sapling init                        set this plot up to hold sapling tests
    sapling seed <path::to::function>   root a seed on a function, in the .b file beside it
    sapling test [path or place]        run every test, or only those under a path or place
    sapling scan <dir> [dir ...]        score a source tree's blast radius on its own
    sapling marks <file>                list each function in a file with how its tests stand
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
    keep_out_of_git(&stage)?;

    println!();
    println!("the plot   {}", stage.root.display());
    println!("the stage  {}", stage.dir.display());
    println!();
    println!("Root your first seed on a function you want tests to grow from:");
    println!();
    println!("    sapling seed <path::to::function>");
    Ok(())
}

fn seed(args: &[&str]) -> Result<(), String> {
    let at = here()?;
    let stage = Stage::open(&at)?;
    let surface = look(&stage.root)?;
    let item = match args {
        ["--at", place] => defined_at(&surface, &at, place)?,
        [path] => stage::resolve(&surface, path)?,
        _ => return Err("name one function to root on, as `sapling seed path::to::function` or `sapling seed --at <file>:<line>`".to_string()),
    };
    let (file, line) = crate::seeding::write_skeleton(&stage.root, item)?;
    keep_out_of_git(&stage)?;
    println!("seeded `{}`", stage::qualified(item));
    println!("  its tests   {}:{line}", file.display());
    Ok(())
}

fn defined_at<'s>(surface: &'s Surface, at: &Path, place: &str) -> Result<&'s crate::surface::Item, String> {
    let (file, line) = place.rsplit_once(':').ok_or_else(|| format!("`{place}` names no line; give it as <file>:<line>"))?;
    let line: usize = line.parse().map_err(|_| format!("`{line}` is not a line number"))?;
    let file = at.join(file).canonicalize().map_err(|e| format!("{file}: {e}"))?;
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let defined = crate::marks::defined(&text)?;
    let one = defined.iter().find(|d| d.line == line).ok_or_else(|| format!("no function is defined on line {line} of {}", file.display()))?;
    surface
        .items
        .iter()
        .find(|item| {
            std::fs::canonicalize(&item.module).is_ok_and(|module| module == file)
                && item.name == one.name
                && item.owner.as_deref().map(|o| o.split('<').next().unwrap_or(o).trim()) == one.owner.as_deref()
        })
        .ok_or_else(|| format!("`{}` on line {line} of {} is not in the scan", one.seeded_as(), file.display()))
}

fn marks(args: &[&str]) -> Result<(), String> {
    let [file] = args else {
        return Err("name one source file, as `sapling marks src/lib.rs`".to_string());
    };
    let at = here()?;
    let source = at.join(file).canonicalize().map_err(|e| format!("{file}: {e}"))?;
    let root = crate::paths::project_root(&source)?;
    for mark in crate::marks::marks(&root, &source)? {
        println!("{}", mark.row());
    }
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
    let at = here()?;
    let stage = Stage::open(&at)?;
    let root = stage.root.display().to_string();
    let files = read_rust_files(&[root.as_str()])?;
    let named = args.first().copied();
    let within = named.map(|named| at.join(named)).filter(|path| path.exists()).and_then(|path| path.canonicalize().ok());
    let point = match (named, &within) {
        (_, Some(path)) => crate::ordinary::point_at(path, &crate::ordinary::packages(&files)?),
        (Some(name), None) => {
            let packages = crate::ordinary::packages(&files)?;
            Some(crate::ordinary::point(name, &packages).ok_or_else(|| {
                format!(
                    "`{name}` is neither a path nor a place in the tree. Places start with a package: {}, then a module path, or name a source file.",
                    packages.keys().cloned().collect::<Vec<_>>().join(", ")
                )
            })?)
        }
        _ => None,
    };
    std::env::set_current_dir(&stage.root).map_err(|e| format!("{}: {e}", stage.root.display()))?;
    let grown = crate::growing::run(&stage.root, &stage.dir, &files, within.as_deref())?;
    if let Some(grown) = &grown {
        print!("{}", grown.report);
    }
    let session = stage.dir.join("session");
    let entries = grown.as_ref().map(|g| g.entries.clone()).unwrap_or_default();
    crate::session::remember(&stage.dir, &entries)?;
    crate::session::Session { entries }.write(&session)?;
    let passed = match within.as_deref().is_some_and(|path| path.extension().and_then(|e| e.to_str()) == Some(crate::test_file::EXTENSION)) {
        true => true,
        false => ordinary(&stage, &files, &[], point.as_ref())?,
    };
    open_session(&session)?;
    if !passed || grown.is_some_and(|g| !g.ok) {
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

fn open_session(session: &Path) -> Result<(), String> {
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
