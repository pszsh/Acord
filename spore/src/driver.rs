use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::baseline::Call;
use crate::toolchain::Toolchain;
use crate::wire;

const MAIN: &str = include_str!("../driver/main.rs");
const BUILD: &str = include_str!("../driver/build.rs");
const MANIFEST: &str = "[package]\nname = \"spore-driver\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[[bin]]\nname = \"spore-driver\"\npath = \"main.rs\"\n\n[workspace]\n";
const DRIVER: crate::built::Sources = crate::built::Sources {
    kind: "driver",
    product: "spore-driver",
    files: &[("Cargo.toml", MANIFEST), ("build.rs", BUILD), ("main.rs", MAIN)],
};
const SERVE: &str = "--serve";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    Compile = 1,
    Check = 2,
    Patch = 3,
}

#[derive(Debug)]
pub struct Compiled {
    pub succeeded: bool,
    pub read: Vec<PathBuf>,
    pub objects: Vec<PathBuf>,
    pub missing: Vec<String>,
    pub said: Vec<String>,
}

pub struct Driver {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    told: PathBuf,
    telling: File,
}

impl Compiled {
    pub fn failed(&self, what: String) -> String {
        match self.said.is_empty() {
            true => what,
            false => format!("{what}:\n\n{}", self.said.join("\n\n")),
        }
    }
}

fn uncoloured(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            c => plain.push(c),
        }
    }
    plain
}

fn said(written: &str) -> Vec<String> {
    written
        .lines()
        .filter_map(|line| match serde_json::from_str::<serde_json::Value>(line) {
            Ok(message) => match message.get("$message_type").and_then(serde_json::Value::as_str) {
                Some("diagnostic") => message.get("rendered").and_then(serde_json::Value::as_str).map(|text| uncoloured(text.trim_end())),
                _ => None,
            },
            Err(_) => Some(line.to_owned()),
        })
        .collect()
}

fn has_rustc_library(toolchain: &Toolchain) -> Result<bool, String> {
    let folder = toolchain.sysroot.join("lib").join("rustlib").join(env!("SPORE_HOST")).join("lib");
    let entries = std::fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for entry in entries {
        let name = entry.map_err(|e| format!("{}: {e}", folder.display()))?.file_name();
        if name.to_str().is_some_and(|name| name.starts_with("librustc_driver-") && name.ends_with(".rmeta")) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn built(toolchain: &Toolchain) -> Result<PathBuf, String> {
    if !has_rustc_library(toolchain)? {
        let release = toolchain.version.lines().next().unwrap_or("");
        return Err(format!(
            "spore compiles through rustc's own library, and this project's toolchain ({release}) does not have it: pin a nightly in rust-toolchain.toml and add its rustc-dev component"
        ));
    }
    crate::built::built(&DRIVER, toolchain)
}

fn request(kind: Request, call: &Call, changed: &BTreeMap<PathBuf, String>, patched: &[Range<usize>]) -> Vec<u8> {
    let mut request = Vec::new();
    wire::put_u32(&mut request, kind as u32);
    call.put(&mut request);
    wire::put_u32(&mut request, changed.len() as u32);
    for (path, text) in changed {
        wire::put_text(&mut request, &path.display().to_string());
        wire::put_text(&mut request, text);
    }
    wire::put_u32(&mut request, patched.len() as u32);
    for range in patched {
        wire::put_u32(&mut request, range.start as u32);
        wire::put_u32(&mut request, range.end as u32);
    }
    request
}

fn answered<T>(read: Result<T, String>) -> Result<T, String> {
    read.map_err(|e| format!("spore's driver's answer is cut short: {e}"))
}

impl Driver {
    pub fn start(binary: &Path) -> Result<Driver, String> {
        static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let folder = crate::built::home()?.join("told");
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let told = folder.join(format!("{}-{}", std::process::id(), STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let written = File::create(&told).map_err(|e| format!("{}: {e}", told.display()))?;
        let telling = File::open(&told).map_err(|e| format!("{}: {e}", told.display()))?;
        let mut child = Command::new(binary)
            .arg(SERVE)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(written)
            .spawn()
            .map_err(|e| format!("spore could not start {}: {e}", binary.display()))?;
        let input = child.stdin.take().expect("the driver's input is piped");
        let output = BufReader::new(child.stdout.take().expect("the driver's output is piped"));
        Ok(Driver { child, input, output, told, telling })
    }

    pub fn compile(&mut self, kind: Request, call: &Call, changed: &BTreeMap<PathBuf, String>, patched: &[Range<usize>]) -> Result<Compiled, String> {
        self.input
            .write_all(&request(kind, call, changed, patched))
            .and_then(|()| self.input.flush())
            .map_err(|e| format!("spore's driver stopped listening: {e}"))?;
        let succeeded = answered(wire::read_u32(&mut self.output))? == 0;
        let read = answered(wire::read_texts(&mut self.output))?.into_iter().map(PathBuf::from).collect();
        let objects = answered(wire::read_texts(&mut self.output))?.into_iter().map(PathBuf::from).collect();
        let missing = answered(wire::read_texts(&mut self.output))?;
        let mut written = String::new();
        self.telling.read_to_string(&mut written).map_err(|e| format!("{}: {e}", self.told.display()))?;
        Ok(Compiled { succeeded, read, objects, missing, said: said(&written) })
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.told);
    }
}
