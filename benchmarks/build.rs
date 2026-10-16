use std::path::{Path, PathBuf};
use std::process::Command;

fn llvm_major() -> String {
    let rustc = std::env::var("RUSTC").expect("cargo names the rustc it builds with");
    let out = Command::new(rustc).arg("-vV").output().expect("rustc reports its version");
    let report = String::from_utf8_lossy(&out.stdout).into_owned();
    let version = report
        .lines()
        .find_map(|line| line.strip_prefix("LLVM version: "))
        .unwrap_or_else(|| panic!("rustc names its LLVM version: {report}"));
    version.split('.').next().expect("a version has a major number").to_string()
}

fn clang_on(major: &str) -> PathBuf {
    let candidates = [
        PathBuf::from(format!("/opt/homebrew/opt/llvm@{major}/bin/clang")),
        PathBuf::from(format!("/usr/local/opt/llvm@{major}/bin/clang")),
        PathBuf::from(format!("/opt/local/bin/clang-mp-{major}")),
    ];
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("the dav1d programs need a clang on LLVM {major}, the LLVM rustc uses, and none is installed"))
}

fn rust_type(c: &str) -> &'static str {
    match c {
        "int8_t" => "i8",
        "uint8_t" => "u8",
        "int16_t" => "i16",
        "uint16_t" => "u16",
        "int32_t" => "i32",
        other => panic!("a dav1d table of {other} has no Rust type here"),
    }
}

fn without_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('/') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if let Some(after) = tail.strip_prefix("//") {
            rest = after.find('\n').map_or("", |end| &after[end..]);
        } else if let Some(after) = tail.strip_prefix("/*") {
            rest = after.find("*/").map_or("", |end| &after[end + 2..]);
        } else {
            out.push('/');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn factor(tokens: &[&str], at: &mut usize, name: &str) -> i64 {
    let mut sign = 1;
    while tokens[*at] == "-" {
        sign = -sign;
        *at += 1;
    }
    let token = tokens[*at];
    *at += 1;
    sign * token.parse::<i64>().unwrap_or_else(|_| panic!("{name} holds {token:?}, not a number"))
}

fn term(tokens: &[&str], at: &mut usize, name: &str) -> i64 {
    let mut value = factor(tokens, at, name);
    while tokens.get(*at) == Some(&"*") {
        *at += 1;
        value *= factor(tokens, at, name);
    }
    value
}

fn evaluate(tokens: &[&str], name: &str) -> i64 {
    let mut at = 0;
    let mut total = term(tokens, &mut at, name);
    while let Some(&op) = tokens.get(at) {
        at += 1;
        match op {
            "+" => total += term(tokens, &mut at, name),
            "-" => total -= term(tokens, &mut at, name),
            other => panic!("{name} holds {other:?} between its numbers"),
        }
    }
    total
}

fn table(declaration: &str, body: &str) -> String {
    let declaration = declaration.trim().trim_end_matches('=').trim();
    let declaration = declaration.strip_prefix("static const ").expect("a dav1d table is static const");
    let (c_type, rest) = declaration.split_once(' ').expect("a table names its element type");
    let rest = rest.trim();
    let rest = rest.strip_prefix("ALIGN(").map_or(rest, |inner| inner.rsplit_once(',').expect("ALIGN names its alignment").0);
    let (name, dims) = rest.split_once('[').expect("a table has dimensions");
    let dims: Vec<Option<usize>> = format!("[{dims}")
        .split(']')
        .filter_map(|d| d.trim().strip_prefix('['))
        .map(|d| match d.trim() {
            "" => None,
            d => Some(evaluate(&d.split_whitespace().collect::<Vec<_>>(), name) as usize),
        })
        .collect();
    let mut values = String::new();
    let mut count = 0;
    let mut skip_designator = false;
    let mut element = Vec::new();
    for token in body.replace('{', " [ ").replace('}', " ] ").replace(',', " , ").split_whitespace() {
        if skip_designator {
            skip_designator = !token.ends_with(']');
            continue;
        }
        match token {
            "[" => values.push_str(token),
            "]" | "," => {
                if !element.is_empty() {
                    values.push_str(&evaluate(&element, name).to_string());
                    count += 1;
                    element.clear();
                }
                values.push_str(token);
            }
            "=" => {}
            t if t.starts_with('[') => skip_designator = !t.ends_with(']'),
            t => element.push(t),
        }
    }
    let given: usize = dims.iter().flatten().product();
    let dims: Vec<usize> = dims.iter().map(|d| d.unwrap_or(count / given)).collect();
    let expected: usize = dims.iter().product();
    assert_eq!(count, expected, "{name} holds {count} values and its dimensions say {expected}");
    let rust = dims.iter().rev().fold(rust_type(c_type).to_string(), |inner, d| format!("[{inner}; {d}]"));
    let rust_name = name.trim_start_matches("dav1d_").to_uppercase();
    format!("pub(crate) static {rust_name}: {rust} = {values};\n")
}

fn tables(header: &Path, out: &Path) {
    let text = without_comments(&std::fs::read_to_string(header).expect("the dav1d tables read"));
    let mut rust = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("static const ") {
        rest = &rest[at..];
        let open = rest.find('{').expect("a table opens its values");
        let close = rest.find("};").expect("a table closes its values");
        rust.push_str(&table(&rest[..open], &rest[open..=close]));
        rest = &rest[close + 2..];
    }
    std::fs::write(out, rust).expect("the Rust tables are written");
}

fn main() {
    let programs = Path::new("dav1d");
    println!("cargo::rerun-if-changed={}", programs.display());
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("cargo names the build's output directory"));
    tables(&programs.join("tables.h"), &out.join("tables.rs"));
    let mut build = cc::Build::new();
    build.compiler(clang_on(&llvm_major())).define("ACORD_LIBRARY", None).warnings(false);
    let mut entries: Vec<_> = std::fs::read_dir(programs)
        .expect("the dav1d programs are listed")
        .map(|entry| entry.expect("a directory entry reads").path())
        .collect();
    entries.sort();
    for entry in entries {
        let source = if entry.is_dir() {
            let name = entry.file_name().expect("a program directory has a name").to_string_lossy().into_owned();
            entry.join(format!("{name}.c"))
        } else if entry.extension().is_some_and(|extension| extension == "c") {
            entry
        } else {
            continue;
        };
        println!("cargo::rerun-if-changed={}", source.display());
        build.file(source);
    }
    build.compile("dav1d_programs");
}
