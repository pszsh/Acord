use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cargo::GlobalContext;
use cargo::context::{Definition, StringList, Value};

use crate::call::Call;
use crate::workspace::failed;

#[derive(Clone, Debug, PartialEq)]
pub struct Alias {
    pub name: String,
    pub words: Vec<String>,
    pub base: PathBuf,
}

impl Alias {
    fn runs_a_program(&self) -> bool {
        self.words.first().is_some_and(|word| word == "run") && self.words.last().is_some_and(|word| word == "--")
    }

    pub fn expanded(&self, args: &[String]) -> Vec<String> {
        self.words.iter().chain(args).cloned().collect()
    }
}

pub fn read(call: &Call) -> Result<Vec<Alias>, String> {
    let home = cargo::context::homedir(&call.here).ok_or("spore could not find cargo's home directory")?;
    let mut gctx = GlobalContext::new(call.shell(), call.here.clone(), home.clone());
    if !call.unset.is_empty() {
        gctx.set_env(call.vars().into_iter().collect());
    }
    let table = gctx.get::<Option<BTreeMap<String, Value<StringList>>>>("alias").map_err(failed)?.unwrap_or_default();
    Ok(table
        .into_iter()
        .map(|(name, value)| Alias { name, words: value.val.as_slice().to_vec(), base: base(&value.definition, &call.here, &home) })
        .collect())
}

fn base(definition: &Definition, here: &Path, home: &Path) -> PathBuf {
    match definition {
        Definition::Path(file) if file.parent() != Some(home) => definition.root(here).to_path_buf(),
        _ => here.to_path_buf(),
    }
}

pub fn runner(aliases: &[Alias]) -> Result<Option<&Alias>, String> {
    let runners: Vec<&Alias> = aliases.iter().filter(|alias| alias.runs_a_program()).collect();
    match runners[..] {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        _ => {
            let names: Vec<String> = runners.iter().map(|alias| format!("`{}`", alias.name)).collect();
            Err(format!("the cargo aliases {} all run a program; name the one to use, as in `spore {} <command>`", names.join(", "), runners[0].name))
        }
    }
}

pub enum Found {
    Bash(std::process::Command),
    Alias(Alias, Vec<String>),
}

pub fn found(command: &str, args: &[String], call: &Call, home: &Path) -> Result<Found, String> {
    let aliases = read(call)?;
    if let Some(alias) = aliases.iter().find(|alias| alias.name == command) {
        return Ok(Found::Alias(alias.clone(), args.to_vec()));
    }
    let (root, target) = crate::workspace::located(&crate::plain_compiler(call)?, &crate::workspace::Settings::spore(call.clone()))?;
    match crate::templates::prepared(home, &root, &target, command, args, call)? {
        crate::templates::Fit::One(bash) => Ok(Found::Bash(bash)),
        crate::templates::Fit::None(why) => {
            if let Some(script) = script(&root, command)? {
                let mut bash = call.command("bash");
                bash.arg(script).args(args).current_dir(&root);
                return Ok(Found::Bash(bash));
            }
            match runner(&aliases)? {
                Some(runner) => Ok(Found::Alias(runner.clone(), std::iter::once(command.to_string()).chain(args.iter().cloned()).collect())),
                None => Err(why),
            }
        }
    }
}

pub fn script(root: &Path, command: &str) -> Result<Option<PathBuf>, String> {
    let name = format!("{command}.sh");
    let found: Vec<PathBuf> = [root.join(&name), root.join("scripts").join(&name)].into_iter().filter(|path| path.is_file()).collect();
    match &found[..] {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        _ => Err(format!("{} and {} are both `{command}`; run the one you mean", found[0].display(), found[1].display())),
    }
}

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

fn plot(name: &str, alias: &str) -> Result<(PathBuf, PathBuf), String> {
    let parent = std::env::temp_dir().join("spore-aliases").join(name);
    let _ = std::fs::remove_dir_all(&parent);
    let child = parent.join("child");
    let write = |path: PathBuf, text: &str| -> Result<(), String> {
        std::fs::create_dir_all(path.parent().ok_or("a scratch file has a folder")?).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    write(parent.join(".cargo/config.toml"), &format!("[alias]\nxtask = \"{alias}\"\n"))?;
    write(parent.join("home/.keep"), "")?;
    write(child.join("Cargo.toml"), "[package]\nname = \"child\"\nversion = \"0.1.0\"\nedition = \"2024\"\n")?;
    write(child.join("src/main.rs"), "fn main() {}\n")?;
    Ok((parent, child))
}

fn handed_on(name: &str, alias: &str) -> Result<(Vec<String>, PathBuf), String> {
    let (parent, child) = plot(name, alias)?;
    let call = Call { here: child, ..Call::terminal()? };
    match found("install", &["sdr".to_string()], &call, &parent.join("home"))? {
        Found::Alias(alias, args) => Ok((alias.expanded(&args), alias.base.strip_prefix(&parent).map_err(|e| e.to_string())?.to_path_buf())),
        Found::Bash(_) => Err("a script ran".to_string()),
    }
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

#[sapling::seed(found)]
fn a_command_spore_lacks_goes_to_the_xtask_a_parent_workspace_defines() -> Result<(), String> {
    is(
        handed_on("runner", "run --release --package xtask --"),
        Ok((words("run --release --package xtask -- install sdr"), PathBuf::new())),
        "`spore install sdr` in a child of a workspace whose xtask alias ends with `--`",
    )
}

#[sapling::breaks(a_command_spore_lacks_goes_to_the_xtask_a_parent_workspace_defines)]
fn an_alias_that_hands_nothing_on_is_not_a_runner() -> Result<(), String> {
    is(
        handed_on("no-runner", "run --release --package xtask"),
        Ok((words("run --release --package xtask -- install sdr"), PathBuf::new())),
        "`spore install sdr` in a child of a workspace whose xtask alias has no `--`",
    )
}

fn run_scope(args: &str) -> Result<(crate::Input, Vec<String>), String> {
    let named = crate::named("run", &words(args), "Cord, directory, package or crate")?;
    let input = crate::named_input(&named, Path::new("/child"), Some(Path::new("/parent")), "run", "Cord, directory, package or crate")?;
    Ok((input, named.program_args))
}

#[sapling::seed(named_input)]
fn a_package_an_alias_names_is_looked_up_in_the_workspace_that_defines_the_alias() -> Result<(), String> {
    let package = crate::workspace::Scope::Package { at: PathBuf::from("/parent"), names: vec!["xtask".to_string()] };
    is(
        run_scope("--release --package xtask -- install sdr"),
        Ok((crate::Input::Scope(package), words("install sdr"))),
        "the words of an xtask alias defined in /parent, run from /child",
    )
}

#[sapling::breaks(a_package_an_alias_names_is_looked_up_in_the_workspace_that_defines_the_alias)]
fn a_cargo_flag_spore_does_not_know_is_refused() -> Result<(), String> {
    let package = crate::workspace::Scope::Package { at: PathBuf::from("/parent"), names: vec!["xtask".to_string()] };
    is(
        run_scope("--profile dev --package xtask -- install sdr"),
        Ok((crate::Input::Scope(package), words("install sdr"))),
        "the same words with `--profile dev`",
    )
}
