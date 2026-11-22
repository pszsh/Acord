use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::call::{ANSWERING, Call};
use crate::read::{Cfg, Kind, Package, Read, Target};
use crate::script::{self, LinkTarget};
use crate::units::{self, Lto, Unit, Units};
use crate::workspace::Compiler;

pub struct Layout {
    pub dir: PathBuf,
    pub deps: PathBuf,
    pub build: PathBuf,
    pub fingerprints: PathBuf,
    pub incremental: PathBuf,
}

impl Layout {
    pub fn new(target_dir: &Path, profile: &str) -> Layout {
        let dir = target_dir.join(profile);
        Layout {
            deps: dir.join("deps"),
            build: dir.join("build"),
            fingerprints: dir.join(".fingerprint"),
            incremental: dir.join("incremental"),
            dir,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(String, OsString)>,
    pub unset: Vec<String>,
    pub cwd: PathBuf,
}

impl Invocation {
    pub fn line(&self) -> String {
        self.joined(|_| true)
    }

    pub fn output_line(&self) -> String {
        self.joined(|arg| arg != "--color=always")
    }

    fn joined(&self, kept: impl Fn(&std::ffi::OsStr) -> bool) -> String {
        std::iter::once(self.program.as_os_str())
            .chain(self.args.iter().map(OsString::as_os_str).filter(|arg| kept(arg)))
            .map(|part| part.to_string_lossy().into_owned())
            .collect::<Vec<String>>()
            .join(" ")
    }

    pub fn command(&self) -> std::process::Command {
        let mut command = std::process::Command::new(&self.program);
        command.args(&self.args).current_dir(&self.cwd);
        for key in &self.unset {
            command.env_remove(key);
        }
        for (key, value) in &self.env {
            command.env(key, value);
        }
        command
    }

    fn set(&mut self, key: &str, value: impl Into<OsString>) {
        let value = value.into();
        match self.env.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.env.push((key.to_string(), value)),
        }
    }

    fn has(&self, key: &str) -> bool {
        self.env.iter().any(|(k, _)| k == key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Linkable,
    Metadata,
    Plain,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Produced {
    pub path: PathBuf,
    pub crate_type: String,
    pub flavor: Flavor,
    pub uplifted: Option<PathBuf>,
}

pub struct Plan<'a> {
    pub read: &'a Read,
    pub units: &'a Units,
    pub layout: Layout,
    pub compiler: &'a Compiler,
    pub call: &'a Call,
    pub jobs: usize,
    pub hashes: Vec<String>,
    to_link: Vec<Vec<usize>>,
    plugins: Vec<Vec<usize>>,
}

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

pub fn fnv(bytes: &[u8], mut hash: u64) -> u64 {
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

pub fn hashed(parts: &[&str]) -> String {
    let mut hash = FNV_OFFSET;
    for part in parts {
        hash = fnv(part.as_bytes(), hash);
        hash = fnv(&[0], hash);
    }
    format!("{hash:016x}")
}

impl<'a> Plan<'a> {
    pub fn new(read: &'a Read, units: &'a Units, compiler: &'a Compiler, call: &'a Call, jobs: usize) -> Plan<'a> {
        let layout = Layout::new(&read.target_dir, &read.profile);
        let mut plan = Plan {
            read,
            units,
            layout,
            compiler,
            call,
            jobs,
            hashes: vec![String::new(); units.units.len()],
            to_link: vec![Vec::new(); units.units.len()],
            plugins: vec![Vec::new(); units.units.len()],
        };
        let mut done = vec![false; units.units.len()];
        for at in 0..units.units.len() {
            plan.settle(at, &mut done);
        }
        plan
    }

    fn settle(&mut self, at: usize, done: &mut [bool]) {
        if done[at] {
            return;
        }
        done[at] = true;
        let unit = &self.units.units[at];
        for dep in &unit.deps {
            self.settle(dep.unit, done);
        }
        let unit = &self.units.units[at];
        let package = &self.read.packages[unit.package];
        let target = &package.targets[unit.target];
        let mut dep_hashes: Vec<&str> = unit.deps.iter().map(|d| self.hashes[d.unit].as_str()).collect();
        dep_hashes.sort();
        let profile = format!("{:?}", unit.profile);
        let lto = format!("{:?}", unit.lto);
        let features = unit.features.join(",");
        let flags = self.rustflags(unit).join(" ");
        let rustc = self.compiler.rustc.display().to_string();
        let root = package.root.display().to_string();
        let run = if unit.run { "run" } else { "compile" };
        let mut parts = vec![
            package.name.as_str(),
            package.version.text.as_str(),
            root.as_str(),
            target.name.as_str(),
            run,
            features.as_str(),
            profile.as_str(),
            lto.as_str(),
            target.edition.as_str(),
            rustc.as_str(),
            flags.as_str(),
        ];
        parts.extend(dep_hashes);
        self.hashes[at] = hashed(&parts);

        let mut to_link = Vec::new();
        let mut plugins = Vec::new();
        if !unit.run && target.kind != Kind::Script {
            to_link.extend(unit.deps.iter().map(|d| d.unit).filter(|&d| self.units.units[d].run));
        }
        for dep in &unit.deps {
            let dep_unit = &self.units.units[dep.unit];
            let dep_target = &self.read.packages[dep_unit.package].targets[dep_unit.target];
            if dep_unit.run {
                continue;
            }
            match (units::for_host(dep_target), units::linkable(dep_target)) {
                (true, _) => plugins.extend(self.to_link[dep.unit].iter().copied()),
                (false, true) => to_link.extend(self.to_link[dep.unit].iter().copied()),
                (false, false) => {}
            }
        }
        dedup(&mut to_link);
        dedup(&mut plugins);
        self.to_link[at] = to_link;
        self.plugins[at] = plugins;
    }

    fn standard_unit(&self, unit: &Unit) -> bool {
        self.read.standard && unit.role == units::Role::Normal
    }

    fn lto_for(&self, unit: &Unit) -> Lto {
        let through_cranelift = self.rustflags(unit).iter().any(|flag| flag.starts_with("-Zcodegen-backend="));
        match (&unit.lto, through_cranelift) {
            (Lto::Run(_), true) => Lto::Off,
            (Lto::OnlyBitcode, true) => Lto::OnlyObject,
            (lto, _) => lto.clone(),
        }
    }

    pub fn rustflags(&self, unit: &Unit) -> Vec<String> {
        let package = &self.read.packages[unit.package];
        let mut flags = self.compiler.flags();
        if self.standard_unit(unit) {
            flags.extend(["--sysroot=/dev/null", "-Zinline-mir"].map(str::to_string));
        }
        match &self.compiler.llvm_for {
            Some(glue) if *glue == package.name => flags.into_iter().filter(|f| !f.starts_with("-Zcodegen-backend=")).collect(),
            _ => flags,
        }
    }

    pub fn out_dir(&self, at: usize) -> PathBuf {
        let unit = &self.units.units[at];
        let package = &self.read.packages[unit.package];
        match unit.run || package.targets[unit.target].kind == Kind::Script {
            true => self.layout.build.join(format!("{}-{}", package.name, self.hashes[at])),
            false => self.layout.deps.clone(),
        }
    }

    pub fn script_out_dir(&self, run: usize) -> PathBuf {
        self.out_dir(run).join("out")
    }

    pub fn script_binary(&self, compile: usize) -> PathBuf {
        let unit = &self.units.units[compile];
        let target = &self.read.packages[unit.package].targets[unit.target];
        self.out_dir(compile).join(format!("{}-{}{}", target.crate_name, self.hashes[compile], std::env::consts::EXE_SUFFIX))
    }

    pub fn produced(&self, at: usize) -> Vec<Produced> {
        let unit = &self.units.units[at];
        let package = &self.read.packages[unit.package];
        let target = &package.targets[unit.target];
        let dir = self.out_dir(at);
        let stem = format!("{}-{}", target.crate_name, self.hashes[at]);
        let uplift = |name: String| match unit.primary && unit.role == units::Role::Normal {
            true => Some(self.layout.dir.join(name)),
            false => None,
        };
        let (dll_prefix, dll_suffix, exe) = (std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX, std::env::consts::EXE_SUFFIX);
        let mut produced = Vec::new();
        for crate_type in units::crate_types(target) {
            let (file, flavor, uplifted) = match crate_type.as_str() {
                "lib" | "rlib" => (format!("lib{stem}.rlib"), Flavor::Linkable, None),
                "dylib" => (format!("{dll_prefix}{stem}{dll_suffix}"), Flavor::Linkable, uplift(format!("{dll_prefix}{}{dll_suffix}", target.crate_name))),
                "proc-macro" => (format!("{dll_prefix}{stem}{dll_suffix}"), Flavor::Linkable, None),
                "cdylib" => (format!("{dll_prefix}{stem}{dll_suffix}"), Flavor::Plain, uplift(format!("{dll_prefix}{}{dll_suffix}", target.crate_name))),
                "staticlib" => match cfg!(windows) {
                    true => (format!("{stem}.lib"), Flavor::Plain, uplift(format!("{}.lib", target.crate_name))),
                    false => (format!("lib{stem}.a"), Flavor::Plain, uplift(format!("lib{}.a", target.crate_name))),
                },
                _ if target.kind == Kind::Script => (format!("{stem}{exe}"), Flavor::Plain, None),
                _ => (format!("{stem}{exe}"), Flavor::Plain, uplift(format!("{}{exe}", target.name))),
            };
            produced.push(Produced { path: dir.join(file), crate_type, flavor, uplifted });
        }
        if emits_metadata(target) {
            produced.push(Produced {
                path: dir.join(format!("lib{stem}.rmeta")),
                crate_type: "rmeta".to_string(),
                flavor: Flavor::Metadata,
                uplifted: None,
            });
        }
        produced
    }

    fn target_libdir(&self) -> PathBuf {
        match &self.compiler.sysroot {
            Some(sysroot) => sysroot.join("lib").join("rustlib").join(&self.read.host).join("lib"),
            None => self.compiler.libraries.join("rustlib").join(&self.read.host).join("lib"),
        }
    }

    pub fn program(&self, at: usize, outputs: &HashMap<usize, script::Output>) -> Result<Invocation, String> {
        let unit = &self.units.units[at];
        let package = &self.read.packages[unit.package];
        let path = self
            .produced(at)
            .into_iter()
            .find_map(|p| p.uplifted)
            .ok_or_else(|| format!("{} made nothing to run", package.name))?;
        let mut search = vec![self.layout.dir.clone()];
        for output in outputs.values() {
            for library in &output.library_paths {
                let dir = script::searched(&library.flag);
                if dir.starts_with(&self.layout.dir) && !search.iter().any(|s| s == dir) {
                    search.push(dir.to_path_buf());
                }
            }
        }
        search.push(self.layout.deps.clone());
        search.push(self.target_libdir());
        let mut invocation = self.base_env(package, search)?;
        invocation.program = path;
        invocation.cwd = self.call.here.clone();
        for dep in &unit.deps {
            if self.units.units[dep.unit].run {
                for (key, value) in &outputs[&dep.unit].env {
                    invocation.set(key, value.clone());
                }
            }
        }
        self.apply_env_config(&mut invocation);
        Ok(invocation)
    }

    fn plugin_paths(&self, at: usize, outputs: &HashMap<usize, script::Output>) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for &plugin in &self.plugins[at] {
            for path in &outputs[&plugin].library_paths {
                let dir = script::searched(&path.flag);
                if dir.starts_with(&self.layout.dir) {
                    paths.push(dir.to_path_buf());
                }
            }
        }
        paths
    }

    pub fn dep_info(&self, at: usize) -> PathBuf {
        let unit = &self.units.units[at];
        let target = &self.read.packages[unit.package].targets[unit.target];
        self.out_dir(at).join(format!("{}-{}.d", target.crate_name, self.hashes[at]))
    }

    fn base_env(&self, package: &Package, search: Vec<PathBuf>) -> Result<Invocation, String> {
        let mut invocation = Invocation {
            program: PathBuf::new(),
            args: Vec::new(),
            env: Vec::new(),
            unset: self.call.unset.clone(),
            cwd: package.root.clone(),
        };
        let var = dylib_path_var();
        let inherited: Vec<PathBuf> = self.call.var(var).map(|v| std::env::split_paths(&v).collect()).unwrap_or_default();
        let mut paths = search;
        let was_empty = inherited.is_empty();
        paths.extend(inherited);
        if cfg!(target_os = "macos") && was_empty {
            if let Some(home) = self.call.var("HOME") {
                paths.push(PathBuf::from(home).join("lib"));
            }
            paths.push(PathBuf::from("/usr/local/lib"));
            paths.push(PathBuf::from("/usr/lib"));
        }
        invocation.set(var, std::env::join_paths(paths).map_err(|e| format!("a library path cannot be joined: {e}"))?);
        invocation.set("CARGO", self.call.spore.clone());
        invocation.set("CARGO_MANIFEST_DIR", package.root.clone());
        invocation.set("CARGO_MANIFEST_PATH", package.manifest.clone());
        invocation.set("CARGO_PKG_VERSION_MAJOR", package.version.major.to_string());
        invocation.set("CARGO_PKG_VERSION_MINOR", package.version.minor.to_string());
        invocation.set("CARGO_PKG_VERSION_PATCH", package.version.patch.to_string());
        invocation.set("CARGO_PKG_VERSION_PRE", package.version.pre.clone());
        invocation.set("CARGO_PKG_VERSION", package.version.text.clone());
        invocation.set("CARGO_PKG_NAME", package.name.clone());
        for (key, value) in &package.env {
            invocation.set(key, value.clone());
        }
        Ok(invocation)
    }

    fn apply_env_config(&self, invocation: &mut Invocation) {
        for (key, value) in &self.read.env {
            if !invocation.has(key) {
                invocation.set(key, value.clone());
            }
        }
    }

    pub fn compile(&self, at: usize, outputs: &HashMap<usize, script::Output>) -> Result<Invocation, String> {
        let unit = &self.units.units[at];
        let package = &self.read.packages[unit.package];
        let target = &package.targets[unit.target];
        let profile = &unit.profile;
        let mut search = vec![self.compiler.libraries.clone(), self.layout.deps.clone()];
        search.extend(self.plugin_paths(at, outputs));
        search.push(self.target_libdir());
        let mut invocation = self.base_env(package, search)?;
        invocation.set(ANSWERING, "1");
        invocation.program = self.compiler.rustc.clone();
        let args = &mut invocation.args;
        let mut arg = |a: &str| args.push(OsString::from(a));
        arg("--crate-name");
        arg(&target.crate_name);
        arg(&format!("--edition={}", target.edition));
        let (src, cwd) = match package.local {
            true => match target.src.strip_prefix(&self.read.root) {
                Ok(relative) => (relative.to_path_buf(), self.read.root.clone()),
                Err(_) => (target.src.clone(), package.root.clone()),
            },
            false => (target.src.clone(), package.root.clone()),
        };
        invocation.cwd = cwd;
        let args = &mut invocation.args;
        let mut arg = |a: &str| args.push(OsString::from(a));
        arg(&src.display().to_string());
        if self.call.color() {
            arg("--color=always");
        }
        let crate_types = units::crate_types(target);
        for crate_type in &crate_types {
            arg("--crate-type");
            arg(crate_type);
        }
        match emits_metadata(target) {
            true => arg("--emit=dep-info,metadata,link"),
            false => arg("--emit=dep-info,link"),
        }
        let contains_dylib = crate_types.iter().any(|t| t == "dylib");
        if (units::for_host(target) && target.kind != Kind::Script) || (contains_dylib && !unit.primary) {
            arg("-C");
            arg("prefer-dynamic");
        }
        if profile.opt_level != "0" {
            arg("-C");
            arg(&format!("opt-level={}", profile.opt_level));
        }
        if profile.panic != "unwind" {
            arg("-C");
            arg(&format!("panic={}", profile.panic));
        }
        if profile.panic == "immediate-abort" {
            arg("-Z");
            arg("unstable-options");
        }
        match &self.lto_for(unit) {
            Lto::Run(None) => {
                arg("-C");
                arg("lto");
            }
            Lto::Run(Some(name)) => {
                arg("-C");
                arg(&format!("lto={name}"));
            }
            Lto::Off => {
                arg("-C");
                arg("lto=off");
                arg("-C");
                arg("embed-bitcode=no");
            }
            Lto::ObjectAndBitcode => {}
            Lto::OnlyBitcode => {
                arg("-C");
                arg("linker-plugin-lto");
            }
            Lto::OnlyObject => {
                arg("-C");
                arg("embed-bitcode=no");
            }
        }
        if let Some(n) = profile.codegen_units {
            arg("-C");
            arg(&format!("codegen-units={n}"));
        }
        if let Some(debuginfo) = &profile.debuginfo {
            arg("-C");
            arg(&format!("debuginfo={debuginfo}"));
            if let Some(split) = &profile.split_debuginfo
                && (!cfg!(windows) || split == "packed")
            {
                arg("-C");
                arg(&format!("split-debuginfo={split}"));
            }
        }
        if package.local {
            for flag in &package.lint_flags {
                arg(flag);
            }
        }
        for flag in &profile.rustflags {
            arg(flag);
        }
        let zero = profile.opt_level == "0";
        match (zero, profile.debug_assertions, profile.overflow_checks) {
            (false, true, true) => {
                arg("-C");
                arg("debug-assertions=on");
            }
            (false, true, false) => {
                for a in ["-C", "debug-assertions=on", "-C", "overflow-checks=off"] {
                    arg(a);
                }
            }
            (false, false, true) => {
                arg("-C");
                arg("overflow-checks=on");
            }
            (false, false, false) => {}
            (true, false, true) => {
                for a in ["-C", "debug-assertions=off", "-C", "overflow-checks=on"] {
                    arg(a);
                }
            }
            (true, false, false) => {
                arg("-C");
                arg("debug-assertions=off");
            }
            (true, true, false) => {
                arg("-C");
                arg("overflow-checks=off");
            }
            (true, true, true) => {}
        }
        for feature in &unit.features {
            arg("--cfg");
            arg(&format!("feature=\"{feature}\""));
        }
        arg("--check-cfg");
        arg("cfg(docsrs,test)");
        let declared: Vec<String> = package.declared_features.iter().map(|f| format!("\"{f}\"")).collect();
        arg("--check-cfg");
        arg(&format!("cfg(feature, values({}))", declared.join(", ")));
        arg("-C");
        arg(&format!("metadata={}", self.hashes[at]));
        arg("-C");
        arg(&format!("extra-filename=-{}", self.hashes[at]));
        if profile.rpath {
            arg("-C");
            arg("rpath");
        }
        let out_dir = self.out_dir(at);
        arg("--out-dir");
        arg(&out_dir.display().to_string());
        if profile.incremental {
            arg("-C");
            arg(&format!("incremental={}", self.layout.incremental.display()));
        }
        if let Some(strip) = &profile.strip {
            arg("-C");
            arg(&format!("strip={strip}"));
        }
        if self.standard_unit(unit) {
            arg("-Z");
            arg("force-unstable-if-unmarked");
        }
        arg("-L");
        arg(&format!("dependency={}", self.layout.deps.display()));
        for dep in &unit.deps {
            let dep_unit = &self.units.units[dep.unit];
            let Some(name) = &dep.extern_name else { continue };
            if dep_unit.run {
                continue;
            }
            let dep_target = &self.read.packages[dep_unit.package].targets[dep_unit.target];
            if !units::linkable(dep_target) {
                continue;
            }
            for produced in self.produced(dep.unit).iter().filter(|p| p.flavor == Flavor::Linkable) {
                arg("--extern");
                arg(&format!("{name}={}", produced.path.display()));
            }
        }
        if units::for_host(target) && target.kind != Kind::Script {
            arg("--extern");
            arg("proc_macro");
        }
        if !package.local {
            arg("--cap-lints");
            arg("allow");
        }
        for flag in self.rustflags(unit) {
            arg(&flag);
        }
        let mut library_paths: Vec<&script::LibraryPath> = Vec::new();
        for &run in &self.to_link[at] {
            library_paths.extend(outputs[&run].library_paths.iter());
        }
        library_paths.sort_by_key(|p| !p.built);
        for path in library_paths {
            arg("-L");
            arg(&path.flag);
        }
        let pass_l = matches!(target.kind, Kind::Lib { .. }) || !package.targets.iter().any(|t| matches!(t.kind, Kind::Lib { .. }));
        for &run in &self.to_link[at] {
            let output = &outputs[&run];
            let own = self.units.units[run].package == unit.package;
            if own && pass_l {
                for link in &output.library_links {
                    arg("-l");
                    arg(link);
                }
            }
            for (link_target, link_arg) in &output.linker_args {
                if applies(link_target, target) && (own || *link_target == LinkTarget::Cdylib) {
                    arg("-C");
                    arg(&format!("link-arg={link_arg}"));
                }
            }
        }
        let own_runs: Vec<usize> = unit.deps.iter().map(|d| d.unit).filter(|&d| self.units.units[d].run).collect();
        for &run in &own_runs {
            let output = &outputs[&run];
            for cfg in &output.cfgs {
                invocation.args.push("--cfg".into());
                invocation.args.push(cfg.into());
            }
            for check in &output.check_cfgs {
                invocation.args.push("--check-cfg".into());
                invocation.args.push(check.into());
            }
        }
        if let Some(&run) = own_runs.first() {
            invocation.set("OUT_DIR", self.script_out_dir(run));
        }
        for &run in &own_runs {
            for (key, value) in &outputs[&run].env {
                invocation.set(key, value.clone());
            }
        }
        if unit.primary {
            invocation.set("CARGO_PRIMARY_PACKAGE", "1");
        }
        if target.kind == Kind::Bin {
            invocation.set("CARGO_BIN_NAME", target.name.clone());
        }
        invocation.set("CARGO_CRATE_NAME", target.crate_name.clone());
        if self.standard_unit(unit) {
            invocation.set("RUSTC_BOOTSTRAP", "1");
        }
        self.apply_env_config(&mut invocation);
        Ok(invocation)
    }

    pub fn run_script(&self, run: usize, outputs: &HashMap<usize, script::Output>) -> Result<Invocation, String> {
        let unit = &self.units.units[run];
        let package = &self.read.packages[unit.package];
        let compile = unit
            .deps
            .iter()
            .map(|d| d.unit)
            .find(|&d| !self.units.units[d].run)
            .ok_or_else(|| format!("the build script of {} has nothing to run", package.name))?;
        let mut search = vec![self.layout.dir.clone(), self.layout.deps.clone()];
        search.extend(self.plugin_paths(run, outputs));
        search.push(self.target_libdir());
        let mut invocation = self.base_env(package, search)?;
        invocation.set(ANSWERING, "1");
        invocation.program = self.script_binary(compile);
        invocation.cwd = package.root.clone();
        let profile = &unit.profile;
        invocation.set("OUT_DIR", self.script_out_dir(run));
        invocation.set("NUM_JOBS", self.jobs.to_string());
        invocation.set("TARGET", self.read.host.clone());
        invocation.set("HOST", self.read.host.clone());
        invocation.set("DEBUG", profile.debuginfo.is_some().to_string());
        invocation.set("OPT_LEVEL", profile.opt_level.clone());
        invocation.set("PROFILE", if profile.release { "release" } else { "debug" });
        invocation.set("RUSTC", self.compiler.rustc.clone());
        invocation.set("RUSTDOC", self.compiler.rustc.with_file_name(format!("rustdoc{}", std::env::consts::EXE_SUFFIX)));
        if let Some(links) = &package.links {
            invocation.set("CARGO_MANIFEST_LINKS", links.clone());
        }
        for feature in &unit.features {
            invocation.set(&format!("CARGO_FEATURE_{}", envify(feature)), "1");
        }
        for (key, value) in cfg_env(&self.read.cfg, &unit.features, profile.debug_assertions) {
            invocation.set(&key, value);
        }
        invocation.set("CARGO_ENCODED_RUSTFLAGS", self.rustflags(unit).join("\x1f"));
        invocation.unset.extend(["RUSTFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"].map(str::to_string));
        for dep in &unit.deps {
            let dep_unit = &self.units.units[dep.unit];
            if !dep_unit.run {
                continue;
            }
            let Some(links) = &self.read.packages[dep_unit.package].links else { continue };
            for (key, value) in &outputs[&dep.unit].metadata {
                invocation.set(&format!("DEP_{}_{}", envify(links), envify(key)), value.clone());
            }
        }
        self.apply_env_config(&mut invocation);
        Ok(invocation)
    }
}

fn dedup(list: &mut Vec<usize>) {
    let mut seen = std::collections::HashSet::new();
    list.retain(|x| seen.insert(*x));
}

fn emits_metadata(target: &Target) -> bool {
    units::crate_types(target).iter().all(|t| t == "lib" || t == "rlib")
}

fn applies(link_target: &LinkTarget, target: &Target) -> bool {
    let cdylib = matches!(&target.kind, Kind::Lib { crate_types, .. } if crate_types.iter().any(|t| t == "cdylib"));
    match link_target {
        LinkTarget::All => true,
        LinkTarget::Cdylib => cdylib,
        LinkTarget::Bins => target.kind == Kind::Bin,
        LinkTarget::Bin(name) => target.kind == Kind::Bin && target.name == *name,
        LinkTarget::Tests | LinkTarget::Benches | LinkTarget::Examples => false,
    }
}

pub fn envify(name: &str) -> String {
    name.chars().flat_map(char::to_uppercase).map(|c| if c == '-' { '_' } else { c }).collect()
}

pub fn dylib_path_var() -> &'static str {
    if cfg!(windows) {
        "PATH"
    } else if cfg!(target_os = "macos") {
        "DYLD_FALLBACK_LIBRARY_PATH"
    } else {
        "LD_LIBRARY_PATH"
    }
}

fn cfg_env(cfg: &[Cfg], features: &[String], debug_assertions: bool) -> Vec<(String, String)> {
    let mut map: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    map.insert("feature".to_string(), features.to_vec());
    if debug_assertions {
        map.insert("debug_assertions".to_string(), Vec::new());
    }
    for entry in cfg {
        match entry {
            Cfg::Name(name) if name == "debug_assertions" => {}
            Cfg::Name(name) => {
                map.insert(name.clone(), Vec::new());
            }
            Cfg::Pair(key, value) => map.entry(key.clone()).or_default().push(value.clone()),
        }
    }
    map.into_iter().map(|(key, values)| (format!("CARGO_CFG_{}", envify(&key)), values.join(","))).collect()
}

fn lto_asked_of_rustc(name: &str, on_llvm: bool) -> Result<Vec<String>, String> {
    let dir = std::env::temp_dir().join("spore-lto").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[profile.release]\nlto = true\n");
    std::fs::write(dir.join("Cargo.toml"), manifest).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").map_err(|e| e.to_string())?;
    let call = Call::kept(&dir, &["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"])?;
    let compiler = Compiler { llvm_for: on_llvm.then(|| name.to_string()), ..crate::spore_compiler(&call)? };
    let settings = crate::workspace::Settings { target_dir: Some(dir.join("target")), ..crate::workspace::Settings::spore(call.clone()) };
    let built = crate::workspace::build(crate::workspace::Task::Build, &crate::workspace::Scope::Directory(dir.clone()), &compiler, &settings)
        .map_err(|why| format!("{why}\n{}", call.said()))?;
    let line = built.compiles.iter().find(|line| line.contains(&format!("--crate-name {name} "))).ok_or_else(|| format!("{name} was not compiled"))?;
    let words: Vec<&str> = line.split_whitespace().collect();
    Ok(words.windows(2).filter(|pair| pair[0] == "-C" && pair[1].starts_with("lto")).map(|pair| pair[1].to_string()).collect())
}

#[sapling::seed(lto_for)]
fn a_release_profile_asking_for_lto_builds_through_cranelift_without_it() -> Result<(), String> {
    let got = lto_asked_of_rustc("lto_cranelift", false);
    if got == Ok(vec!["lto=off".to_string()]) { Ok(()) } else { Err(format!("the LTO a release build with `lto = true` asks of rustc through Cranelift: got {got:?}, wanted [\"lto=off\"]")) }
}

#[sapling::breaks(a_release_profile_asking_for_lto_builds_through_cranelift_without_it)]
fn a_package_left_on_llvm_keeps_its_lto() -> Result<(), String> {
    let got = lto_asked_of_rustc("lto_llvm", true);
    if got == Ok(vec!["lto=off".to_string()]) { Ok(()) } else { Err(format!("the LTO the same build asks of rustc with the package on LLVM: got {got:?}, wanted [\"lto=off\"]")) }
}
