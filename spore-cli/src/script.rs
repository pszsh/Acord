use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    All,
    Cdylib,
    Bins,
    Bin(String),
    Tests,
    Benches,
    Examples,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryPath {
    pub flag: String,
    pub built: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Output {
    pub library_paths: Vec<LibraryPath>,
    pub library_links: Vec<String>,
    pub linker_args: Vec<(LinkTarget, String)>,
    pub cfgs: Vec<String>,
    pub check_cfgs: Vec<String>,
    pub env: Vec<(String, String)>,
    pub metadata: Vec<(String, String)>,
    pub rerun_if_changed: Vec<PathBuf>,
    pub rerun_if_env_changed: Vec<String>,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
}

const RESERVED: &[&str] = &[
    "rustc-flags=",
    "rustc-link-lib=",
    "rustc-link-search=",
    "rustc-link-arg-cdylib=",
    "rustc-cdylib-link-arg=",
    "rustc-link-arg-bins=",
    "rustc-link-arg-bin=",
    "rustc-link-arg-tests=",
    "rustc-link-arg-benches=",
    "rustc-link-arg-examples=",
    "rustc-link-arg=",
    "rustc-cfg=",
    "rustc-check-cfg=",
    "rustc-env=",
    "warning=",
    "rerun-if-changed=",
    "rerun-if-env-changed=",
];

pub fn parse(stdout: &str, package: &str, bins: &[String], out_dir: &Path) -> Result<Output, String> {
    let mut output = Output::default();
    for line in stdout.lines() {
        let line = line.trim();
        let (key, value) = if let Some(data) = line.strip_prefix("cargo::") {
            split(data, line, package)?
        } else if let Some(data) = line.strip_prefix("cargo:") {
            match RESERVED.iter().any(|reserved| data.starts_with(reserved)) {
                true => split(data, line, package)?,
                false => ("metadata", data),
            }
        } else {
            continue;
        };
        let value = value.trim_end();
        let path_of = |flag: &str| LibraryPath { flag: flag.to_string(), built: searched(flag).starts_with(out_dir) };
        match key {
            "rustc-flags" => flags(value, package, &mut output, &path_of)?,
            "rustc-link-lib" => output.library_links.push(value.to_string()),
            "rustc-link-search" => output.library_paths.push(path_of(value)),
            "rustc-link-arg-cdylib" | "rustc-cdylib-link-arg" => output.linker_args.push((LinkTarget::Cdylib, value.to_string())),
            "rustc-link-arg-bins" => {
                if bins.is_empty() {
                    return Err(format!("the build script of {package} printed `{line}`, and {package} has no binary"));
                }
                output.linker_args.push((LinkTarget::Bins, value.to_string()));
            }
            "rustc-link-arg-bin" => {
                let (bin, arg) = value
                    .split_once('=')
                    .ok_or_else(|| format!("the build script of {package} printed `{line}`, which names no binary"))?;
                if !bins.iter().any(|b| b == bin) {
                    return Err(format!("the build script of {package} printed `{line}`, and {package} has no binary named {bin}"));
                }
                output.linker_args.push((LinkTarget::Bin(bin.to_string()), arg.to_string()));
            }
            "rustc-link-arg-tests" => output.linker_args.push((LinkTarget::Tests, value.to_string())),
            "rustc-link-arg-benches" => output.linker_args.push((LinkTarget::Benches, value.to_string())),
            "rustc-link-arg-examples" => output.linker_args.push((LinkTarget::Examples, value.to_string())),
            "rustc-link-arg" => output.linker_args.push((LinkTarget::All, value.to_string())),
            "rustc-cfg" => output.cfgs.push(value.to_string()),
            "rustc-check-cfg" => output.check_cfgs.push(value.to_string()),
            "rustc-env" => {
                let (name, set) = value
                    .split_once('=')
                    .ok_or_else(|| format!("the build script of {package} printed `{line}`, which sets no value"))?;
                match name {
                    "RUSTC_BOOTSTRAP" => output
                        .warnings
                        .push(format!("the build script of {package} cannot set RUSTC_BOOTSTRAP, and spore did not")),
                    _ => output.env.push((name.to_string(), set.to_string())),
                }
            }
            "warning" => output.warnings.push(value.to_string()),
            "error" => output.errors.push(value.to_string()),
            "rerun-if-changed" => output.rerun_if_changed.push(PathBuf::from(value)),
            "rerun-if-env-changed" => output.rerun_if_env_changed.push(value.to_string()),
            "metadata" => {
                let (name, set) = value
                    .split_once('=')
                    .ok_or_else(|| format!("the build script of {package} printed `{line}`, which sets no value"))?;
                output.metadata.push((name.to_string(), set.to_string()));
            }
            other => return Err(format!("the build script of {package} printed `{line}`, and spore knows no `{other}`")),
        }
    }
    Ok(output)
}

fn split<'a>(data: &'a str, line: &str, package: &str) -> Result<(&'a str, &'a str), String> {
    data.split_once('=').ok_or_else(|| format!("the build script of {package} printed `{line}`, which has no `=`"))
}

pub fn searched(flag: &str) -> &Path {
    match flag.split_once('=') {
        Some(("native" | "crate" | "dependency" | "framework" | "all", path)) => Path::new(path),
        _ => Path::new(flag),
    }
}

fn flags(value: &str, package: &str, output: &mut Output, path_of: &dyn Fn(&str) -> LibraryPath) -> Result<(), String> {
    let mut words = value.split_whitespace();
    while let Some(flag) = words.next() {
        let (name, attached) = match flag.get(..2) {
            Some(name @ ("-l" | "-L")) => (name, &flag[2..]),
            _ => return Err(format!("the build script of {package} passed `{flag}` in rustc-flags, which takes only -l and -L")),
        };
        let value = match attached.is_empty() {
            true => words.next().ok_or_else(|| format!("the build script of {package} passed {name} in rustc-flags with nothing after it"))?,
            false => attached,
        };
        match name {
            "-l" => output.library_links.push(value.to_string()),
            _ => output.library_paths.push(path_of(value)),
        }
    }
    Ok(())
}
