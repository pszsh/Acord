use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::call::{ANSWERING, Call};

pub type Values = BTreeMap<String, String>;

pub fn render(text: &str, values: &Values) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let close = after.find("}}").ok_or("a `{{` is never closed")?;
        let key = after[..close].trim();
        out.push_str(values.get(key).ok_or_else(|| format!("`{{{{{key}}}}}` has no value"))?);
        rest = &after[close + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn values(text: &str) -> Result<Values, String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            line.split_once('=')
                .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
                .ok_or_else(|| format!("`{line}` is not a key=value line"))
        })
        .collect()
}

#[derive(Debug, PartialEq)]
pub struct Chosen {
    pub template: String,
    pub script: PathBuf,
    pub values: Values,
}

#[derive(Debug, PartialEq)]
pub struct Project {
    pub file: PathBuf,
    pub values: Values,
}

pub fn project(home: &Path, root: &Path) -> Result<Project, String> {
    let projects = home.join("projects");
    let name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let here = std::fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mut by_name = Project { file: projects.join(name), values: Values::new() };
    let mut by_path = Vec::new();
    for file in project_files(&projects)? {
        let values = read_values(&file)?;
        match values.get("path") {
            Some(path) if std::fs::canonicalize(path).is_ok_and(|path| path == here) => {
                by_path.push(Project { file, values })
            }
            None if file == by_name.file => by_name.values = values,
            _ => {}
        }
    }
    match by_path.len() {
        0 => Ok(by_name),
        1 => Ok(by_path.remove(0)),
        _ => {
            let files: Vec<String> = by_path.iter().map(|project| project.file.display().to_string()).collect();
            Err(format!("{} all claim {} with `path=`", files.join(", "), root.display()))
        }
    }
}

fn project_files(projects: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = match std::fs::read_dir(projects) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", projects.display())),
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();
    Ok(files)
}

fn read_values(file: &Path) -> Result<Values, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    values(&text).map_err(|why| format!("{}: {why}", file.display()))
}

pub enum Fit<T> {
    One(T),
    None(String),
}

pub fn choose(home: &Path, root: &Path, command: &str, project: &Project, call: &Call) -> Result<Chosen, String> {
    match fitting(home, root, command, project, call)? {
        Fit::One(chosen) => Ok(chosen),
        Fit::None(why) => Err(why),
    }
}

fn fitting(home: &Path, root: &Path, command: &str, project: &Project, call: &Call) -> Result<Fit<Chosen>, String> {
    let templates = home.join("templates");
    let mut offering = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&templates) {
        for entry in entries.flatten() {
            let script = entry.path().join(format!("{command}.sh"));
            if script.is_file() {
                offering.push((entry.file_name().to_string_lossy().into_owned(), script));
            }
        }
    }
    offering.sort();
    if offering.is_empty() {
        return Ok(Fit::None(format!("spore has no `{command}` command, and no template in {} has one", templates.display())));
    }
    let mut fitting = Vec::new();
    for (template, script) in offering {
        if project.values.get("template").is_some_and(|named| *named != template) {
            continue;
        }
        if let Some(values) = detect(&home.join("templates").join(&template), root, call)? {
            fitting.push(Chosen { template, script, values });
        }
    }
    match fitting.len() {
        1 => Ok(Fit::One(fitting.remove(0))),
        0 => Ok(Fit::None(format!("no template with a `{command}` fits {}", root.display()))),
        _ => {
            let names: Vec<&str> = fitting.iter().map(|chosen| chosen.template.as_str()).collect();
            Err(format!(
                "{} all fit {}; name one with `template=` in {}",
                names.join(", "),
                root.display(),
                project.file.display()
            ))
        }
    }
}

fn detect(template: &Path, root: &Path, call: &Call) -> Result<Option<Values>, String> {
    let script = template.join("detect.sh");
    if !script.is_file() {
        return Err(format!("{} has no detect.sh", template.display()));
    }
    let mut bash = call.command("bash");
    bash.arg(&script).current_dir(root);
    let out = call.captured(&mut bash).map_err(|e| format!("spore could not start bash: {e}"))?;
    if !out.status.success() {
        return Ok(None);
    }
    values(&String::from_utf8_lossy(&out.stdout)).map(Some).map_err(|why| format!("{}: {why}", script.display()))
}

pub fn prepare(home: &Path, root: &Path, target: &Path, command: &str, args: &[String], call: &Call) -> Result<Command, String> {
    match prepared(home, root, target, command, args, call)? {
        Fit::One(bash) => Ok(bash),
        Fit::None(why) => Err(why),
    }
}

pub fn prepared(home: &Path, root: &Path, target: &Path, command: &str, args: &[String], call: &Call) -> Result<Fit<Command>, String> {
    let project = project(home, root)?;
    let chosen = match fitting(home, root, command, &project, call)? {
        Fit::One(chosen) => chosen,
        Fit::None(why) => return Ok(Fit::None(why)),
    };
    let mut filled = chosen.values;
    filled.extend(project.values);
    filled.insert("root".to_string(), root.display().to_string());
    filled.insert("spore".to_string(), call.spore.display().to_string());
    filled.insert("target".to_string(), target.display().to_string());
    let text = std::fs::read_to_string(&chosen.script).map_err(|e| format!("{}: {e}", chosen.script.display()))?;
    let script = render(&text, &filled).map_err(|why| format!("{}: {why}", chosen.script.display()))?;
    let mut bash = call.command("bash");
    bash.arg("-c").arg(script).arg(format!("{command}.sh")).args(args).current_dir(root).env(ANSWERING, "1");
    Ok(Fit::One(bash))
}
