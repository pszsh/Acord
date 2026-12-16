use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

use crate::profile;
use crate::toolchain::Toolchain;
use crate::wire;

#[derive(Clone, Debug)]
pub struct Call {
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

impl Call {
    pub fn crate_name(&self) -> &str {
        self.argument("--crate-name").expect("cargo names every crate it compiles")
    }

    pub fn crate_types(&self) -> impl Iterator<Item = &str> {
        self.args.windows(2).filter(|pair| pair[0] == "--crate-type").map(|pair| pair[1].as_str())
    }

    pub fn output_stem(&self) -> String {
        let extra = self.args.windows(2).find_map(|pair| (pair[0] == "-C").then(|| pair[1].strip_prefix("extra-filename=")).flatten()).unwrap_or("");
        match self.crate_types().any(|kind| kind == "bin") {
            true => format!("{}{extra}", self.crate_name()),
            false => format!("lib{}{extra}", self.crate_name()),
        }
    }

    pub fn depends_on(&self, stem: &str) -> bool {
        self.args.windows(2).filter(|pair| pair[0] == "--extern").filter_map(|pair| pair[1].split_once('=')).any(|(_, path)| {
            Path::new(path).file_stem().is_some_and(|file| file == stem)
        })
    }

    pub fn argument(&self, flag: &str) -> Option<&str> {
        self.args.windows(2).find(|pair| pair[0] == flag).map(|pair| pair[1].as_str())
    }

    fn read(path: &Path) -> Result<Call, String> {
        let mut bytes = Vec::new();
        std::fs::File::open(path).and_then(|mut file| file.read_to_end(&mut bytes)).map_err(|e| format!("{}: {e}", path.display()))?;
        Call::parsed(&mut bytes.as_slice()).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn parsed(input: &mut &[u8]) -> Result<Call, String> {
        let args = wire::read_texts(input)?;
        let cwd = PathBuf::from(wire::read_text(input)?);
        let env = (0..wire::read_u32(input)?).map(|_| Ok((wire::read_text(input)?, wire::read_text(input)?))).collect::<Result<_, String>>()?;
        Ok(Call { args, cwd, env })
    }

    pub fn put(&self, output: &mut Vec<u8>) {
        wire::put_texts(output, self.args.iter().map(String::as_str));
        wire::put_text(output, &self.cwd.display().to_string());
        wire::put_u32(output, self.env.len() as u32);
        for (key, value) in &self.env {
            wire::put_text(output, key);
            wire::put_text(output, value);
        }
    }
}

pub struct Baseline {
    pub calls: Vec<Call>,
    pub artifacts: BTreeMap<String, Vec<PathBuf>>,
    pub target_directory: PathBuf,
}

#[derive(Deserialize)]
struct Message {
    reason: String,
    target: Option<Target>,
    #[serde(default)]
    filenames: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_default_members: Vec<String>,
    target_directory: PathBuf,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

const LIBRARY_KINDS: [&str; 6] = ["lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"];

impl Target {
    fn key(&self) -> Option<String> {
        let crate_name = self.name.replace('-', "_");
        match (self.kind.iter().any(|kind| LIBRARY_KINDS.contains(&kind.as_str())), self.kind.iter().any(|kind| kind == "bin")) {
            (true, _) => Some(format!("{crate_name}-lib")),
            (false, true) => Some(format!("{crate_name}-bin")),
            (false, false) => None,
        }
    }
}

fn ran(command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command.output().map_err(|e| format!("spore could not run cargo: {e}"))?;
    match output.status.success() {
        true => Ok(output.stdout),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
    }
}

fn cargo(toolchain: &Toolchain, target: Option<&Path>) -> Command {
    let mut cargo = toolchain.cargo();
    if let Some(target) = target {
        cargo.env("CARGO_TARGET_DIR", target).env_remove("CARGO_BUILD_TARGET_DIR");
    }
    cargo
}

fn metadata(manifest: &Path, toolchain: &Toolchain, target: Option<&Path>) -> Result<Metadata, String> {
    let printed = ran(cargo(toolchain, target).args(["metadata", "--format-version", "1", "--no-deps", "--manifest-path"]).arg(manifest))?;
    serde_json::from_slice(&printed).map_err(|e| format!("cargo's metadata for {} did not read: {e}", manifest.display()))
}

fn expected(metadata: &Metadata) -> BTreeMap<String, String> {
    metadata
        .packages
        .iter()
        .filter(|package| metadata.workspace_default_members.contains(&package.id))
        .flat_map(|package| package.targets.iter().filter_map(|target| Some((target.key()?, package.name.clone()))))
        .collect()
}

struct Build<'a> {
    manifest: &'a Path,
    toolchain: &'a Toolchain,
    driver: &'a Path,
    target: Option<&'a Path>,
    calls: PathBuf,
}

impl Build<'_> {
    fn cargo(&self, command: &str) -> Command {
        let mut cargo = cargo(self.toolchain, self.target);
        cargo.arg(command).arg("--manifest-path").arg(self.manifest).args(profile::Profile::Run.cargo_args());
        cargo
    }

    fn built(&self) -> Result<BTreeMap<String, Vec<PathBuf>>, String> {
        let printed = ran(self
            .cargo("build")
            .arg("--message-format=json-render-diagnostics")
            .env("RUSTC_WORKSPACE_WRAPPER", self.driver)
            .env(crate::CALLS, &self.calls))?;
        let mut artifacts = BTreeMap::new();
        for line in printed.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()) {
            let message: Message = serde_json::from_slice(line).map_err(|e| format!("cargo printed a message spore could not read: {e}"))?;
            if let (true, Some(key)) = (message.reason == "compiler-artifact", message.target.as_ref().and_then(Target::key)) {
                artifacts.insert(key, message.filenames);
            }
        }
        Ok(artifacts)
    }

    fn cleaned(&self, package: &str) -> Result<(), String> {
        ran(self.cargo("clean").args(["--package", package])).map(drop)
    }

    fn missing<'k>(&self, expected: &'k BTreeMap<String, String>) -> Vec<(&'k String, &'k String)> {
        expected.iter().filter(|(key, _)| !self.calls.join(key).exists()).collect()
    }
}

fn calls_folder(target: &Path, manifest: &Path) -> PathBuf {
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(manifest, &mut hasher);
    target.join(profile::Profile::Run.name()).join("calls").join(format!("{:016x}", std::hash::Hasher::finish(&hasher)))
}

pub fn baseline(manifest: &Path, toolchain: &Toolchain, driver: &Path, target: Option<&Path>) -> Result<Baseline, String> {
    let metadata = metadata(manifest, toolchain, target)?;
    let build = Build { manifest, toolchain, driver, target, calls: calls_folder(&metadata.target_directory, manifest) };
    let expected = expected(&metadata);
    let mut artifacts = build.built()?;
    let missing = build.missing(&expected);
    if !missing.is_empty() {
        for (_, package) in &missing {
            build.cleaned(package)?;
        }
        artifacts = build.built()?;
    }
    if let Some((key, _)) = build.missing(&expected).first() {
        return Err(format!("cargo built {key} without spore's driver seeing it"));
    }
    let calls = expected.keys().map(|key| Call::read(&build.calls.join(key))).collect::<Result<_, _>>()?;
    artifacts.retain(|key, _| expected.contains_key(key));
    Ok(Baseline { calls, artifacts, target_directory: metadata.target_directory })
}
