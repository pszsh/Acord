use std::path::{Path, PathBuf};
use std::process::Command;

use acord_benchmarks::{load, same, Dav1d, Lang, Program, Published, Suite, Truth, PROGRAMS};

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("acord-reference-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("the scratch directory is made");
    dir
}

fn built(program: &Program, published: &Published, lang: Lang, dir: &Path) -> PathBuf {
    let exe = dir.join(format!("{}-{}", program.name, lang.label()));
    let mut build = match (lang, published.suite) {
        (Lang::C, Suite::BenchmarksGame) => {
            let mut cc = Command::new("clang");
            cc.args(["-O3", "-fomit-frame-pointer", "-mcpu=native", "-I"]).arg(program.source_dir().join("shim"));
            cc
        }
        (Lang::C, Suite::Plb2) => {
            let mut cc = Command::new("clang");
            cc.args(["-O3", "-fwrapv", "-flto"]);
            cc
        }
        (Lang::Rust, Suite::BenchmarksGame) => {
            let mut rustc = Command::new("rustc");
            rustc.args(["-C", "opt-level=3", "-C", "target-cpu=native", "-C", "codegen-units=1"]);
            rustc
        }
        (Lang::Rust, Suite::Plb2) => {
            let mut rustc = Command::new("rustc");
            rustc.args(["-C", "debuginfo=0", "-C", "opt-level=3"]);
            rustc
        }
        _ => unreachable!("only C and Rust are built"),
    };
    build.arg(program.source(lang)).arg("-o").arg(&exe);
    if lang == Lang::C {
        build.arg("-lm");
    }
    let out = build.output().expect("the compiler starts");
    assert!(out.status.success(), "{} {}: {}", program.name, lang.label(), String::from_utf8_lossy(&out.stderr));
    exe
}

fn command(program: &Program, lang: Lang, exe: Option<&Path>) -> Command {
    match lang {
        Lang::C | Lang::Rust => Command::new(exe.expect("a built program")),
        Lang::Node => {
            let mut node = Command::new("node");
            node.arg(program.source(lang));
            node
        }
        Lang::CPython => {
            let mut python = Command::new("python3");
            python.arg("-OO").arg(program.source(lang));
            python
        }
        Lang::PyPy => {
            let mut pypy = Command::new("pypy3");
            pypy.arg(program.source(lang));
            pypy
        }
    }
}

struct Ran {
    output: Vec<u8>,
    cpu: f64,
    elapsed: f64,
}

fn ran(program: Command, size: &str) -> Ran {
    let mut timed = Command::new("/usr/bin/time");
    timed.arg("-p").arg(program.get_program()).args(program.get_args()).arg(size);
    let out = timed.output().expect("the timer starts");
    let report = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{program:?} {size}: {report}");
    let field = |name: &str| -> f64 {
        report
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix(name).map(|value| value.trim().parse::<f64>()))
            .unwrap_or_else(|| panic!("{program:?} reported no {name}: {report}"))
            .expect("the timer prints seconds")
    };
    Ran { output: out.stdout, cpu: field("user ") + field("sys "), elapsed: field("real ") }
}

fn validate(program: &Program, published: &Published, langs: &[Lang], dir: &Path) {
    let runs: Vec<(Lang, Option<PathBuf>)> = langs
        .iter()
        .map(|&lang| (lang, matches!(lang, Lang::C | Lang::Rust).then(|| built(program, published, lang, dir))))
        .collect();
    if let Some(small) = published.small {
        let wanted = program.published_output();
        for (lang, exe) in &runs {
            let got = ran(command(program, *lang, exe.as_deref()), small);
            assert!(
                same(published.compare, &got.output, &wanted),
                "{} {} at {small} differs from the published output",
                program.name,
                lang.label()
            );
        }
    }
    let mut first: Option<Vec<u8>> = None;
    let mut c_seconds: Option<f64> = None;
    for (lang, exe) in &runs {
        let times = if *lang == Lang::CPython { 1 } else { 3 };
        let best = (0..times)
            .map(|_| ran(command(program, *lang, exe.as_deref()), published.full))
            .min_by(|a, b| measure(published, a).total_cmp(&measure(published, b)))
            .expect("a program runs at least once");
        if let Some(wanted) = published.full_output {
            assert!(
                same(published.compare, &best.output, wanted.as_bytes()),
                "{} {} at {} differs from the published output",
                program.name,
                lang.label(),
                published.full
            );
        }
        match &first {
            Some(wanted) => assert!(
                same(published.compare, &best.output, wanted),
                "{} {} at {} differs from {}",
                program.name,
                lang.label(),
                published.full,
                runs[0].0.label()
            ),
            None => first = Some(best.output.clone()),
        }
        let seconds = measure(published, &best);
        let here_over_c = c_seconds.map(|c| seconds / c);
        if *lang == Lang::C {
            c_seconds = Some(seconds);
        }
        let there = published.seconds.iter().find(|(l, _)| l == lang).map(|&(_, s)| s);
        let there_c = published.seconds.iter().find(|(l, _)| *l == Lang::C).map(|&(_, s)| s);
        let there_over_c = there.zip(there_c).map(|(s, c)| s / c);
        println!(
            "row\t{}\t{}\t{}\t{seconds:.3}\t{}\t{}\t{}",
            program.name,
            lang.label(),
            published.full,
            there.map_or("-".to_string(), |s| format!("{s:.3}")),
            here_over_c.map_or("1".to_string(), |r| format!("{r:.2}")),
            there_over_c.map_or("-".to_string(), |r| format!("{r:.2}")),
        );
    }
}

fn dav1d_row(program: &Program, found: &Dav1d, dir: &Path) {
    let exe = dir.join(format!("{}-c", program.name));
    let out = Command::new("clang")
        .args(["-O3", "-mcpu=native"])
        .args(program.c_sources())
        .arg("-o")
        .arg(&exe)
        .output()
        .expect("the compiler starts");
    assert!(out.status.success(), "{} c: {}", program.name, String::from_utf8_lossy(&out.stderr));
    let calls = found.full.to_string();
    let best = (0..3)
        .map(|_| ran(Command::new(&exe), &calls))
        .min_by(|a, b| a.cpu.total_cmp(&b.cpu))
        .expect("a program runs at least once");
    let per_call = best.cpu / found.full as f64 * 1.0e9;
    println!(
        "dav1d\t{}\t{}\t{}\t{:.3}\t{per_call:.1}\t{:.1}\t{:.1}",
        program.name, found.function, found.full, best.cpu, found.c_ns, found.neon_ns
    );
}

fn measure(published: &Published, ran: &Ran) -> f64 {
    match published.suite {
        Suite::BenchmarksGame => ran.cpu,
        Suite::Plb2 => ran.elapsed,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--bench").collect();
    let only: Option<Vec<&str>> = args.iter().find_map(|a| a.strip_prefix("only=")).map(|n| n.split(',').collect());
    let without: Vec<&str> = args.iter().find_map(|a| a.strip_prefix("without=")).map_or(Vec::new(), |n| n.split(',').collect());
    let dir = scratch();
    println!("load\t{}", load());
    for program in PROGRAMS.iter().filter(|p| only.as_ref().is_none_or(|names| names.contains(&p.name))) {
        match &program.truth {
            Truth::Value(_) => println!("row\t{}\tnothing published", program.name),
            Truth::Dav1d(found) => dav1d_row(program, found, &dir),
            Truth::Published(published) => {
                let langs: Vec<Lang> = published
                    .seconds
                    .iter()
                    .map(|&(lang, _)| lang)
                    .filter(|lang| !without.contains(&lang.label()))
                    .collect();
                validate(program, published, &langs, &dir);
            }
        }
    }
    println!("load\t{}", load());
    let _ = std::fs::remove_dir_all(&dir);
}
