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
