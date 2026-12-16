use std::collections::HashMap;

use crate::read::{Kind, Package, Profile, Read, Target};
use crate::workspace::Task;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Normal,
    Script,
    Host,
}

impl Role {
    fn of_dependency(self, parent_is_script: bool, dep_is_proc_macro: bool) -> Role {
        match self == Role::Host || parent_is_script || dep_is_proc_macro {
            true => Role::Host,
            false => Role::Normal,
        }
    }

    fn of_script(self) -> Role {
        match self {
            Role::Host => Role::Host,
            Role::Normal | Role::Script => Role::Script,
        }
    }

    fn faces_host(self) -> bool {
        self == Role::Host
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Lto {
    Run(Option<String>),
    Off,
    OnlyBitcode,
    ObjectAndBitcode,
    OnlyObject,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub package: usize,
    pub target: usize,
    pub run: bool,
    pub role: Role,
    pub features: Vec<String>,
    pub profile: Profile,
    pub primary: bool,
    pub lto: Lto,
    pub deps: Vec<Dep>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dep {
    pub unit: usize,
    pub extern_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    package: usize,
    target: usize,
    run: bool,
    role: Role,
    features: Vec<String>,
    profile: Profile,
}

pub struct Units {
    pub units: Vec<Unit>,
    pub roots: Vec<usize>,
}

pub fn units(read: &Read, task: Task) -> Result<Units, String> {
    let mut graph = Graph { read, units: Vec::new(), index: HashMap::new(), pending: Vec::new() };
    let mut roots = Vec::new();
    for &at in &read.selected {
        for target in root_targets(&read.packages[at], task)? {
            roots.push(graph.compile(at, target, Role::Normal));
        }
    }
    while let Some(at) = graph.pending.pop() {
        let deps = graph.deps_of(at);
        graph.units[at].deps = deps;
    }
    graph.connect_links();
    let mut units = graph.units;
    for unit in &mut units {
        unit.primary = read.selected.contains(&unit.package);
    }
    lto(read, &mut units, &roots);
    Ok(Units { units, roots })
}

fn root_targets(package: &Package, task: Task) -> Result<Vec<usize>, String> {
    let enabled = |target: &Target| {
        target.required_features.iter().flatten().all(|f| package.features.normal.contains(f))
    };
    let of_kind = |wanted: fn(&Kind) -> bool| -> Vec<usize> {
        (0..package.targets.len()).filter(|&t| wanted(&package.targets[t].kind) && enabled(&package.targets[t])).collect()
    };
    let bins = of_kind(|kind| *kind == Kind::Bin);
    match task {
        Task::Build => {
            let lib = lib_of(package);
            Ok(lib.into_iter().chain(bins).collect())
        }
        Task::Run => {
            let chosen: Vec<usize> = match &package.default_run {
                Some(name) => bins.into_iter().filter(|&t| package.targets[t].name == *name).collect(),
                None => bins,
            };
            Ok(chosen)
        }
        Task::Bench => Ok(of_kind(|kind| matches!(kind, Kind::Bench { .. }))),
    }
}

fn lib_of(package: &Package) -> Option<usize> {
    package.targets.iter().position(|t| matches!(t.kind, Kind::Lib { .. }))
}

fn script_of(package: &Package) -> Option<usize> {
    package.targets.iter().position(|t| t.kind == Kind::Script)
}

fn proc_macro(target: &Target) -> bool {
    matches!(target.kind, Kind::Lib { proc_macro: true, .. })
}

pub fn linkable(target: &Target) -> bool {
    match &target.kind {
        Kind::Lib { crate_types, .. } => {
            crate_types.iter().any(|t| matches!(t.as_str(), "lib" | "rlib" | "dylib" | "proc-macro"))
        }
        Kind::Bin | Kind::Bench { .. } | Kind::Script => false,
    }
}

pub fn crate_types(target: &Target) -> Vec<String> {
    match &target.kind {
        Kind::Lib { crate_types, .. } => crate_types.clone(),
        Kind::Bin | Kind::Bench { .. } | Kind::Script => vec!["bin".to_string()],
    }
}

pub fn under_libtest(target: &Target) -> bool {
    target.kind == Kind::Bench { harness: true }
}

fn executable(target: &Target) -> bool {
    matches!(target.kind, Kind::Bin | Kind::Bench { .. })
}

pub fn for_host(target: &Target) -> bool {
    proc_macro(target) || target.kind == Kind::Script
}

struct Graph<'r> {
    read: &'r Read,
    units: Vec<Unit>,
    index: HashMap<Key, usize>,
    pending: Vec<usize>,
}

impl Graph<'_> {
    fn compile(&mut self, package: usize, target: usize, role: Role) -> usize {
        let p = &self.read.packages[package];
        let features = match role.faces_host() {
            true => p.features.host.clone(),
            false => p.features.normal.clone(),
        };
        let profile = match role {
            Role::Normal => p.profiles.normal.clone(),
            Role::Script => p.profiles.script.clone(),
            Role::Host => p.profiles.host.clone(),
        };
        self.unit(package, target, false, role, features, profile)
    }

    fn run(&mut self, package: usize, script: usize, parent: Role) -> usize {
        let p = &self.read.packages[package];
        let features = match parent.faces_host() {
            true => p.features.host.clone(),
            false => p.features.normal.clone(),
        };
        let profile = match parent {
            Role::Host => p.profiles.run_host.clone(),
            Role::Normal | Role::Script => p.profiles.run_normal.clone(),
        };
        self.unit(package, script, true, parent.of_script(), features, profile)
    }

    fn unit(&mut self, package: usize, target: usize, run: bool, role: Role, features: Vec<String>, profile: Profile) -> usize {
        let key = Key { package, target, run, role, features: features.clone(), profile: profile.clone() };
        if let Some(&at) = self.index.get(&key) {
            return at;
        }
        let at = self.units.len();
        self.units.push(Unit {
            package,
            target,
            run,
            role,
            features,
            profile,
            primary: false,
            lto: Lto::OnlyObject,
            deps: Vec::new(),
        });
        self.index.insert(key, at);
        self.pending.push(at);
        at
    }

    fn deps_of(&mut self, at: usize) -> Vec<Dep> {
        let Unit { package, target, run, role, .. } = self.units[at].clone();
        let read = self.read;
        let p = &read.packages[package];
        if run {
            return vec![Dep { unit: self.compile(package, target, role.of_script()), extern_name: None }];
        }
        let is_script = p.targets[target].kind == Kind::Script;
        let takes_dev = matches!(p.targets[target].kind, Kind::Bench { .. });
        let mut deps = Vec::new();
        for group in &p.groups {
            let used = group.edges.iter().any(|e| {
                let active = match role.faces_host() {
                    true => e.active.host,
                    false => e.active.normal,
                };
                e.build == is_script && (e.transitive || takes_dev) && e.platform && active
            });
            if !used {
                continue;
            }
            let dep = &read.packages[group.to];
            let Some(lib) = lib_of(dep) else { continue };
            let dep_role = role.of_dependency(is_script, proc_macro(&dep.targets[lib]));
            deps.push(Dep { unit: self.compile(group.to, lib, dep_role), extern_name: Some(group.extern_name.clone()) });
        }
        if is_script {
            return deps;
        }
        if let Some(script) = script_of(p) {
            deps.push(Dep { unit: self.run(package, script, role), extern_name: None });
        }
        if executable(&p.targets[target])
            && let Some(lib) = lib_of(p)
        {
            let lib_role = role.of_dependency(false, proc_macro(&p.targets[lib]));
            deps.push(Dep { unit: self.compile(package, lib, lib_role), extern_name: Some(p.targets[lib].crate_name.clone()) });
        }
        deps
    }

    fn connect_links(&mut self) {
        let mut added: Vec<(usize, usize)> = Vec::new();
        for parent in 0..self.units.len() {
            let Some(own_run) = self.units[parent].deps.iter().map(|d| d.unit).find(|&d| self.units[d].run) else {
                continue;
            };
            for dep in &self.units[parent].deps {
                let other = &self.units[dep.unit];
                let other_package = &self.read.packages[other.package];
                if other.run
                    || other.package == self.units[parent].package
                    || !linkable(&other_package.targets[other.target])
                    || other_package.links.is_none()
                {
                    continue;
                }
                if let Some(their_run) = other.deps.iter().map(|d| d.unit).find(|&d| self.units[d].run) {
                    added.push((own_run, their_run));
                }
            }
        }
        for (run, theirs) in added {
            if !self.units[run].deps.iter().any(|d| d.unit == theirs) {
                self.units[run].deps.push(Dep { unit: theirs, extern_name: None });
            }
        }
    }
}

fn can_lto(crate_type: &str) -> bool {
    matches!(crate_type, "bin" | "staticlib" | "cdylib")
}

fn dynamic(crate_type: &str) -> bool {
    matches!(crate_type, "dylib" | "cdylib" | "proc-macro")
}

fn needs_object(crate_types: &[String]) -> bool {
    crate_types.iter().any(|t| can_lto(t) || dynamic(t))
}

fn when_needs_object(crate_types: &[String]) -> Lto {
    match crate_types.iter().all(|t| t == "dylib") {
        true => Lto::OnlyObject,
        false => Lto::ObjectAndBitcode,
    }
}

fn lto(read: &Read, units: &mut [Unit], roots: &[usize]) {
    let mut chosen: Vec<Option<Lto>> = vec![None; units.len()];
    for &root in roots {
        let target = &read.packages[units[root].package].targets[units[root].target];
        let types = crate_types(target);
        let root_lto = match &units[root].profile.lto {
            crate::read::Lto::No => Lto::OnlyObject,
            crate::read::Lto::Off => Lto::Off,
            _ if for_host(target) => Lto::OnlyObject,
            _ if needs_object(&types) => when_needs_object(&types),
            _ => Lto::OnlyBitcode,
        };
        let mut work = vec![(root, root_lto)];
        while let Some((at, parent)) = work.pop() {
            let target = &read.packages[units[at].package].targets[units[at].target];
            let types = crate_types(target);
            let lto = if for_host(target) {
                Lto::OnlyObject
            } else if types.iter().all(|t| can_lto(t)) {
                match &units[at].profile.lto {
                    crate::read::Lto::Named(name) => Lto::Run(Some(name.clone())),
                    crate::read::Lto::Off => Lto::Off,
                    crate::read::Lto::Yes => Lto::Run(None),
                    crate::read::Lto::No => Lto::OnlyObject,
                }
            } else {
                match (&parent, needs_object(&types)) {
                    (Lto::Run(_), false) => Lto::OnlyBitcode,
                    (Lto::Run(_), true) | (Lto::OnlyBitcode, true) => when_needs_object(&types),
                    (Lto::Off, _) => Lto::Off,
                    (_, false) | (Lto::OnlyObject, true) | (Lto::ObjectAndBitcode, true) => parent.clone(),
                }
            };
            let merged = match &chosen[at] {
                None => lto,
                Some(seen) => {
                    let merged = merged_lto(&lto, seen);
                    if merged == *seen {
                        continue;
                    }
                    merged
                }
            };
            chosen[at] = Some(merged.clone());
            for dep in &units[at].deps {
                work.push((dep.unit, merged.clone()));
            }
        }
    }
    for (unit, lto) in units.iter_mut().zip(chosen) {
        unit.lto = lto.unwrap_or(Lto::OnlyObject);
    }
}

fn merged_lto(new: &Lto, seen: &Lto) -> Lto {
    match (new, seen) {
        (Lto::OnlyBitcode, Lto::OnlyBitcode) => Lto::OnlyBitcode,
        (Lto::OnlyObject, Lto::OnlyObject) => Lto::OnlyObject,
        (Lto::Run(s), _) | (_, Lto::Run(s)) => Lto::Run(s.clone()),
        (Lto::Off, _) | (_, Lto::Off) => Lto::Off,
        (Lto::ObjectAndBitcode, _) | (_, Lto::ObjectAndBitcode) => Lto::ObjectAndBitcode,
        (Lto::OnlyObject, Lto::OnlyBitcode) | (Lto::OnlyBitcode, Lto::OnlyObject) => Lto::ObjectAndBitcode,
    }
}
