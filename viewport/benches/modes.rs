use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use acord_benchmarks::{load, runtimes, same, summary, Lang, Program, Truth, PROGRAMS};
use acord_core::eval::evaluate_document_with_interp;
use acord_viewport::EditorState;

const BUDGET: Duration = Duration::from_secs(2);
const LEAST_SAMPLES: usize = 5;
const MOST_SAMPLES: usize = 200;
const WARM_CALLS: usize = 20;

struct Loop {
    once: f64,
    twice: f64,
    samples: usize,
    result: Vec<u8>,
}

impl Loop {
    fn one(&self) -> f64 {
        self.twice - self.once
    }
}

fn elapsed_ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

fn measure(what: &str, mut run: impl FnMut(usize) -> Vec<u8>) -> Loop {
    let started = Instant::now();
    let mut found = Loop { once: f64::INFINITY, twice: f64::INFINITY, samples: 0, result: Vec::new() };
    while found.samples < LEAST_SAMPLES || (started.elapsed() < BUDGET && found.samples < MOST_SAMPLES) {
        let at = Instant::now();
        let first = run(1);
        let once = elapsed_ms(at);
        let at = Instant::now();
        let second = run(2);
        let twice = elapsed_ms(at);
        assert_eq!(first, second, "{what} gave one result run once and another run twice");
        found.once = found.once.min(once);
        found.twice = found.twice.min(twice);
        found.result = first;
        found.samples += 1;
    }
    found
}

fn report(program: &Program, mode: &str, found: &Loop, truth: &[u8]) {
    assert!(
        same(program.compare, &found.result, truth),
        "{} under {mode} printed {:?}, and the truth is {:?}",
        program.name,
        summary(&found.result),
        summary(truth)
    );
    println!(
        "row\t{}\t{mode}\t{:.3}\t{:.3}\t{:.3}\t{}\t{}",
        program.name,
        found.once,
        found.twice,
        found.one(),
        found.samples,
        summary(&found.result)
    );
}

fn native(program: &Program, truth: &[u8]) {
    for &(label, run) in program.natives {
        let found = measure(program.name, |times| {
            let mut result = Vec::new();
            for _ in 0..times {
                result = black_box(run(black_box(program.size)));
            }
            result
        });
        report(program, label, &found, truth);
    }
}

fn twice_over(cord: &str) -> String {
    let last = cord.trim_end().lines().last().expect("a program ends in its eval line");
    format!("{}\n{last}\n", cord.trim_end())
}

fn editor_for(document: &str) -> EditorState {
    let mut editor = EditorState::new();
    editor.load_doc(document);
    let started = Instant::now();
    while editor.document_layer().is_none() {
        assert!(started.elapsed() < Duration::from_secs(10), "the editor never built its document layer");
        std::thread::sleep(Duration::from_millis(50));
        editor.tick();
    }
    editor
}

fn evaluated(editor: &EditorState, document: &str) -> String {
    let mut interp = editor.new_eval_interpreter();
    let done = evaluate_document_with_interp(&mut interp, document);
    if let Some(error) = done.errors.first() {
        panic!("line {}: {}", error.line, error.error);
    }
    done.results.last().expect("the document evaluates its eval line").result.clone()
}

fn definitions(cord: &str) -> &str {
    cord.trim_end().rsplit_once('\n').expect("a program ends in its eval line").0
}

fn jit(program: &Program, mode: &str, prefix: &str, truth: &[u8]) {
    let once = format!("{prefix}{}", program.at_size());
    let twice = twice_over(&once);
    let editor = editor_for(&format!("{prefix}{}\n", definitions(program.cord)));
    for _ in 0..WARM_CALLS {
        evaluated(&editor, &once);
    }
    let found = measure(program.name, |times| {
        let document = if times == 1 { &once } else { &twice };
        (program.shape)(&evaluated(&editor, document), program.size)
    });
    report(program, mode, &found, truth);
}

fn scratch_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("acord-modes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("the scratch directory is made");
    dir
}

fn spore_run(spore: &Path, cord: &Path, times: usize) -> String {
    let out = Command::new(spore).arg("run").arg(cord).output().expect("spore starts");
    assert!(out.status.success(), "{} run {}: {}", spore.display(), cord.display(), String::from_utf8_lossy(&out.stderr));
    let printed = String::from_utf8_lossy(&out.stdout).into_owned();
    let each = printed.len() / times;
    let first = &printed[..each];
    assert!(
        printed.len() == each * times && (1..times).all(|k| &printed[k * each..(k + 1) * each] == first),
        "{} printed something other than its eval line {times} times",
        cord.display()
    );
    first.strip_suffix('\n').expect("spore ends each eval line with a newline").to_string()
}

fn through_spore(program: &Program, label: &str, spore: &Path, dir: &Path, truth: &[u8]) {
    let once = dir.join(format!("{}.cord", program.name));
    let twice = dir.join(format!("{}-twice.cord", program.name));
    let cord = program.at_size();
    std::fs::write(&once, &cord).expect("the Cord is written");
    std::fs::write(&twice, twice_over(&cord)).expect("the Cord is written");
    spore_run(spore, &once, 1);
    let found = measure(program.name, |times| {
        let cord = if times == 1 { &once } else { &twice };
        (program.shape)(&spore_run(spore, cord, times), program.size)
    });
    report(program, &format!("spore run, {label}"), &found, truth);
}

struct Runtime {
    command: &'static str,
    lang: Lang,
}

const RUNTIMES: [Runtime; 3] = [
    Runtime { command: "python3", lang: Lang::CPython },
    Runtime { command: "pypy3", lang: Lang::PyPy },
    Runtime { command: "node", lang: Lang::Node },
];

fn runtime(program: &Program, rt: &Runtime, dir: &Path, truth: &[u8]) {
    let label = rt.lang.label();
    let published = program.source(rt.lang);
    let written = dir.join(format!("{}-{label}.out", program.name));
    let budget = BUDGET.as_secs_f64().to_string();
    let mut command = Command::new(rt.command);
    match program.truth {
        Truth::Value(_) => command.arg(runtimes().join(format!("programs.{}", rt.lang.extension()))).arg(program.name).arg(&budget),
        Truth::Published(_) if published.is_file() => command
            .arg(runtimes().join(format!("published.{}", rt.lang.extension())))
            .arg(&published)
            .arg(program.size.to_string())
            .arg(&budget)
            .arg(&written),
        Truth::Published(_) | Truth::Dav1d(_) => return,
    };
    let out = command.output().unwrap_or_else(|e| panic!("{} does not start: {e}", rt.command));
    assert!(out.status.success(), "{} {}: {}", rt.command, program.name, String::from_utf8_lossy(&out.stderr));
    let printed = String::from_utf8_lossy(&out.stdout);
    let fields: Vec<&str> = printed.split_whitespace().collect();
    let ms = |field: &str| field.parse::<f64>().unwrap_or_else(|_| panic!("{} timed {field:?}", rt.command));
    let (result, samples) = match (&program.truth, fields.as_slice()) {
        (Truth::Value(_), [_, _, samples, result]) => (result.as_bytes().to_vec(), samples),
        (Truth::Published(_), [_, _, samples]) => (std::fs::read(&written).expect("the driver writes the output"), samples),
        _ => panic!("{} {} printed {printed:?}", rt.command, program.name),
    };
    let found = Loop { once: ms(fields[0]), twice: ms(fields[1]), samples: samples.parse().expect("a sample count"), result };
    report(program, label, &found, truth);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--bench").collect();
    let only: Option<Vec<&str>> =
        args.iter().find_map(|a| a.strip_prefix("only=")).map(|names| names.split(',').collect());
    println!("load\t{}", load());
    let dir = scratch_dir();
    for program in PROGRAMS.iter().filter(|p| only.as_ref().is_none_or(|names| names.contains(&p.name))) {
        let truth = program.truth_at_size(&dir);
        for arg in &args {
            match arg.split_once('=') {
                Some(("only", _)) => {}
                Some(("spore", at)) => {
                    let (label, path) = at.split_once(':').expect("spore=<label>:<path>");
                    through_spore(program, label, Path::new(path), &dir, &truth);
                }
                None if arg == "native" => native(program, &truth),
                None if arg == "jit" => {
                    jit(program, "jit i64", "enable i64\n", &truth);
                    jit(program, "jit a64", "", &truth);
                    jit(program, "jit f64", "enable f64\n", &truth);
                }
                None if arg == "jit-i64" => jit(program, "jit i64", "enable i64\n", &truth),
                None if arg == "runtimes" => {
                    for rt in &RUNTIMES {
                        runtime(program, rt, &dir, &truth);
                    }
                }
                _ => panic!("unknown mode {arg:?}: native, jit, jit-i64, runtimes, spore=<label>:<path> or only=<program>,…"),
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("load\t{}", load());
}
