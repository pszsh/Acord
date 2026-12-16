use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use cargo::compiler::{CompileKind, RustcTargetData};
use cargo::ops::resolve_ws_with_opts;
use cargo::resolver::{CliFeatures, ForceAllTargets, HasDevUnits, Resolve};
use cargo::resolver::features::{FeaturesFor, ResolvedFeatures};
use cargo::util::interning::InternedString;
use cargo::workspace::dependency::DepKind;
use cargo::workspace::profiles::{self, Profiles, UnitFor};
use cargo::GlobalContext;
use cargo::ops::Packages;
use cargo::workspace::{Package as CargoPackage, PackageId, TargetKind, Workspace};
use cargo_platform::Cfg as CargoCfg;

use crate::call::Call;
use crate::workspace::{self, Compiler, Scope, Settings, Task, failed};

#[derive(Debug)]
pub struct Read {
    pub lock: std::fs::File,
    pub root: PathBuf,
    pub target_dir: PathBuf,
    pub profile: String,
    pub host: String,
    pub cfg: Vec<Cfg>,
    pub env: Vec<(String, OsString)>,
    pub packages: Vec<Package>,
    pub selected: Vec<usize>,
    pub standard: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Cfg {
    Name(String),
    Pair(String, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub name: String,
    pub version: Version,
    pub root: PathBuf,
    pub manifest: PathBuf,
    pub member: bool,
    pub local: bool,
    pub links: Option<String>,
    pub default_run: Option<String>,
    pub env: Vec<(String, String)>,
    pub lint_flags: Vec<String>,
    pub declared_features: Vec<String>,
    pub targets: Vec<Target>,
    pub groups: Vec<Group>,
    pub features: Facing<Vec<String>>,
    pub profiles: Roles<Profile>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub text: String,
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub name: String,
    pub crate_name: String,
    pub kind: Kind,
    pub src: PathBuf,
    pub edition: String,
    pub required_features: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Lib { crate_types: Vec<String>, proc_macro: bool },
    Bin,
    Bench { harness: bool },
    Script,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub to: usize,
    pub extern_name: String,
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub build: bool,
    pub transitive: bool,
    pub platform: bool,
    pub active: Facing<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Facing<T> {
    pub normal: T,
    pub host: T,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Roles<T> {
    pub normal: T,
    pub script: T,
    pub host: T,
    pub run_normal: T,
    pub run_host: T,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Profile {
    pub release: bool,
    pub opt_level: String,
    pub lto: Lto,
    pub codegen_units: Option<u32>,
    pub debuginfo: Option<String>,
    pub split_debuginfo: Option<String>,
    pub debug_assertions: bool,
    pub overflow_checks: bool,
    pub rpath: bool,
    pub incremental: bool,
    pub panic: String,
    pub strip: Option<String>,
    pub rustflags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Lto {
    No,
    Off,
    Yes,
    Named(String),
}

pub fn locked(target_dir: &Path, call: &Call) -> Result<std::fs::File, String> {
    let dir = target_dir.join(".spore");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join("lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            call.line(&call.style().line("Waiting", &format!("for another build in {} to finish", target_dir.display())));
            file.lock().map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(file)
        }
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

pub fn lockfile(root: &Path, target_dir: &Path) -> Result<PathBuf, String> {
    let dir = target_dir.join(".spore");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let ours = dir.join("Cargo.lock");
    let copied = dir.join("Cargo.lock.copied");
    let theirs = root.join("Cargo.lock");
    if !theirs.is_file() {
        return Ok(ours);
    }
    let held = std::fs::read(&theirs).map_err(|e| format!("{}: {e}", theirs.display()))?;
    if !ours.is_file() || std::fs::read(&copied).ok().as_deref() != Some(held.as_slice()) {
        std::fs::write(&ours, &held).map_err(|e| format!("{}: {e}", ours.display()))?;
        std::fs::write(&copied, &held).map_err(|e| format!("{}: {e}", copied.display()))?;
    }
    Ok(ours)
}

pub fn read(scope: &Scope, compiler: &Compiler, settings: &Settings, task: Task) -> Result<Read, String> {
    let gctx = workspace::context(scope.place(), compiler, settings)?;
    let ws = workspace::opened(scope, &gctx, settings)?;
    let features = CliFeatures::from_command_line(&[], false, true).map_err(failed)?;
    resolved(&gctx, ws, &scope.packages(), &features, settings, task, false)
}

pub const STANDARD_CRATES: [&str; 8] =
    ["std", "core", "alloc", "proc_macro", "panic_unwind", "panic_abort", "compiler_builtins", "sysroot"];

pub fn read_standard_library(source: &Path, compiler: &Compiler, settings: &Settings) -> Result<Read, String> {
    let gctx = workspace::context(source, compiler, settings)?;
    let mut ws = Workspace::new(&source.join("Cargo.toml"), &gctx).map_err(failed)?;
    ws.set_require_optional_deps(false);
    let packages = Packages::Packages(STANDARD_CRATES.map(str::to_string).to_vec());
    let features = ["panic-unwind", "backtrace", "default"].map(str::to_string);
    let features = CliFeatures::from_command_line(&features, false, false).map_err(failed)?;
    resolved(&gctx, ws, &packages, &features, settings, Task::Build, true)
}

fn resolved(
    gctx: &GlobalContext,
    mut ws: Workspace<'_>,
    packages: &Packages,
    features: &CliFeatures,
    settings: &Settings,
    task: Task,
    standard: bool,
) -> Result<Read, String> {
    let dev_units = match task {
        Task::Bench => HasDevUnits::Yes,
        Task::Build | Task::Run => HasDevUnits::No,
    };
    let target_dir = ws.target_dir().into_path_unlocked();
    let lock = locked(&target_dir, &settings.call)?;
    ws.set_requested_lockfile_path(Some(lockfile(ws.root(), &target_dir)?));
    let specs = packages.to_package_id_specs(&ws).map_err(failed)?;
    let selected_ids: Vec<PackageId> = packages.get_packages(&ws).map_err(failed)?.iter().map(|p| p.package_id()).collect();
    let kinds = [CompileKind::Host];
    let mut target_data = RustcTargetData::new(&ws, &kinds).map_err(failed)?;
    let resolved = resolve_ws_with_opts(
        &ws,
        &mut target_data,
        &kinds,
        features,
        &specs,
        dev_units,
        ForceAllTargets::No,
        false,
    )
    .map_err(failed)?;
    let [feature_set] = &resolved.specs_and_features[..] else {
        return Err(format!(
            "spore builds with one set of features, and this workspace resolves {}",
            resolved.specs_and_features.len()
        ));
    };
    let resolve = &resolved.targeted_resolve;
    let activated = &feature_set.resolved_features;
    resolved
        .pkg_set
        .download_accessible(resolve, &selected_ids, dev_units, &kinds, &target_data, ForceAllTargets::No)
        .map_err(failed)?;
    let reached = reachable(&selected_ids, dev_units == HasDevUnits::Yes, resolve, activated, &target_data);
    let index: HashMap<PackageId, usize> = reached.iter().enumerate().map(|(at, id)| (*id, at)).collect();
    let profiles = Profiles::new(&ws, InternedString::new(settings.profile)).map_err(failed)?;
    let mut packages = Vec::with_capacity(reached.len());
    for &id in &reached {
        let package = resolved.pkg_set.get_one(id).map_err(failed)?;
        let groups = groups(id, resolve, activated, &target_data, &index, &resolved.pkg_set)?;
        packages.push(converted(package, ws.is_member(package), standard, groups, activated, &profiles)?);
    }
    Ok(Read {
        lock,
        root: ws.root().to_path_buf(),
        target_dir,
        profile: settings.profile.to_string(),
        host: target_data.short_name(&CompileKind::Host).to_string(),
        cfg: target_data.cfg(CompileKind::Host).iter().map(cfg).collect(),
        env: gctx.env_config().map_err(failed)?.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        packages,
        selected: selected_ids.iter().map(|id| index[id]).collect(),
        standard,
    })
}

fn cfg(cfg: &CargoCfg) -> Cfg {
    match cfg {
        CargoCfg::Name(name) => Cfg::Name(name.as_str().to_string()),
        CargoCfg::KeyPair(key, value) => Cfg::Pair(key.as_str().to_string(), value.clone()),
    }
}

fn reachable(
    roots: &[PackageId],
    roots_dev: bool,
    resolve: &Resolve,
    activated: &ResolvedFeatures,
    target_data: &RustcTargetData<'_>,
) -> Vec<PackageId> {
    let mut seen: BTreeSet<PackageId> = BTreeSet::new();
    let mut order = Vec::new();
    let mut work: Vec<PackageId> = roots.to_vec();
    while let Some(id) = work.pop() {
        if !seen.insert(id) {
            continue;
        }
        order.push(id);
        for (dep_id, deps) in resolve.deps(id) {
            let used = deps.iter().any(|dep| {
                let facts = edge(id, dep, activated, target_data);
                let reaches = facts.transitive || (roots_dev && roots.contains(&id));
                reaches && facts.platform && (facts.active.normal || facts.active.host)
            });
            if used {
                work.push(dep_id);
            }
        }
    }
    order
}

fn edge(
    from: PackageId,
    dep: &cargo::workspace::Dependency,
    activated: &ResolvedFeatures,
    target_data: &RustcTargetData<'_>,
) -> Edge {
    let active = |features_for| !dep.is_optional() || activated.is_dep_activated(from, features_for, dep.name_in_toml());
    Edge {
        build: dep.kind() == DepKind::Build,
        transitive: dep.is_transitive(),
        platform: target_data.dep_platform_activated(dep, CompileKind::Host),
        active: Facing { normal: active(FeaturesFor::NormalOrDev), host: active(FeaturesFor::HostDep) },
    }
}

fn groups(
    from: PackageId,
    resolve: &Resolve,
    activated: &ResolvedFeatures,
    target_data: &RustcTargetData<'_>,
    index: &HashMap<PackageId, usize>,
    pkg_set: &cargo::workspace::PackageSet<'_>,
) -> Result<Vec<Group>, String> {
    let mut groups = Vec::new();
    for (to, deps) in resolve.deps(from) {
        let Some(&at) = index.get(&to) else { continue };
        let dep_package = pkg_set.get_one(to).map_err(failed)?;
        let Some(lib) = dep_package.targets().iter().find(|t| t.is_lib()) else { continue };
        let (extern_name, _) = resolve.extern_crate_name_and_dep_name(from, to, lib).map_err(failed)?;
        let mut edges: Vec<Edge> = deps.iter().map(|dep| edge(from, dep, activated, target_data)).collect();
        edges.sort_by_key(|e| (e.build, e.transitive, e.platform, e.active.normal, e.active.host));
        groups.push(Group { to: at, extern_name: extern_name.to_string(), edges });
    }
    groups.sort_by_key(|g| g.to);
    Ok(groups)
}

fn converted(
    package: &CargoPackage,
    member: bool,
    standard: bool,
    groups: Vec<Group>,
    activated: &ResolvedFeatures,
    profiles: &Profiles,
) -> Result<Package, String> {
    let id = package.package_id();
    let manifest = package.manifest();
    let version = package.version();
    let local = id.source_id().is_path() && !standard;
    let features_for = |features_for| {
        activated
            .activated_features_unverified(id, features_for)
            .unwrap_or_default()
            .iter()
            .map(|f| f.to_string())
            .collect::<Vec<String>>()
    };
    let profile_for = |unit_for: UnitFor| profiles.get_profile(id, member, local, unit_for, CompileKind::Host);
    let normal = profile_for(UnitFor::new_normal(CompileKind::Host));
    let host = profile_for(UnitFor::new_host(true, CompileKind::Host));
    let script = profile_for(UnitFor::new_normal(CompileKind::Host).for_custom_build());
    let run_normal = profiles.get_profile_run_custom_build(&normal);
    let run_host = profiles.get_profile_run_custom_build(&host);
    let targets = package.targets().iter().filter_map(|t| target(t).transpose()).collect::<Result<Vec<_>, _>>()?;
    let mut declared_features: Vec<String> = package.summary().features().keys().map(|f| f.to_string()).collect();
    declared_features.sort();
    Ok(Package {
        name: package.name().to_string(),
        version: Version {
            text: version.to_string(),
            major: version.major,
            minor: version.minor,
            patch: version.patch,
            pre: version.pre.as_str().to_string(),
        },
        root: package.root().to_path_buf(),
        manifest: package.manifest_path().to_path_buf(),
        member,
        local,
        links: manifest.links().map(str::to_string),
        default_run: manifest.default_run().map(str::to_string),
        env: manifest.metadata().env_vars().map(|(k, v)| (k.to_string(), v.into_owned())).collect(),
        lint_flags: manifest.lint_rustflags().to_vec(),
        declared_features,
        targets,
        groups,
        features: Facing { normal: features_for(FeaturesFor::NormalOrDev), host: features_for(FeaturesFor::HostDep) },
        profiles: Roles {
            normal: profile(&normal),
            script: profile(&script),
            host: profile(&host),
            run_normal: profile(&run_normal),
            run_host: profile(&run_host),
        },
    })
}

fn target(target: &cargo::workspace::Target) -> Result<Option<Target>, String> {
    let kind = match target.kind() {
        TargetKind::Lib(_) => Kind::Lib {
            crate_types: target.rustc_crate_types().iter().map(|t| t.as_str().to_string()).collect(),
            proc_macro: target.proc_macro(),
        },
        TargetKind::Bin => Kind::Bin,
        TargetKind::Bench => Kind::Bench { harness: target.harness() },
        TargetKind::CustomBuild => Kind::Script,
        _ => return Ok(None),
    };
    let src = target
        .src_path()
        .path()
        .ok_or_else(|| format!("spore builds targets from source files, and `{}` has none", target.name()))?;
    Ok(Some(Target {
        name: target.name().to_string(),
        crate_name: target.crate_name(),
        kind,
        src: src.to_path_buf(),
        edition: target.edition().to_string(),
        required_features: target.required_features().cloned(),
    }))
}

fn profile(profile: &profiles::Profile) -> Profile {
    let debuginfo = profile.debuginfo.into_inner();
    let strip = profile.strip.into_inner();
    Profile {
        release: profile.root == profiles::ProfileRoot::Release,
        opt_level: profile.opt_level.to_string(),
        lto: match &profile.lto {
            profiles::Lto::Bool(false) => Lto::No,
            profiles::Lto::Bool(true) => Lto::Yes,
            profiles::Lto::Off => Lto::Off,
            profiles::Lto::Named(name) => Lto::Named(name.to_string()),
        },
        codegen_units: profile.codegen_units,
        debuginfo: (debuginfo != cargo_util_schemas::manifest::TomlDebugInfo::None).then(|| debuginfo.to_string()),
        split_debuginfo: profile.split_debuginfo.map(|s| s.to_string()),
        debug_assertions: profile.debug_assertions,
        overflow_checks: profile.overflow_checks,
        rpath: profile.rpath,
        incremental: profile.incremental,
        panic: profile.panic.to_string(),
        strip: (strip != profiles::StripInner::None).then(|| strip.to_string()),
        rustflags: profile.rustflags.iter().map(|f| f.to_string()).collect(),
    }
}
