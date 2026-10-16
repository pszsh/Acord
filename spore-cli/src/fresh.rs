use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{Value, json};

use crate::command::hashed;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub path: PathBuf,
    pub stamp: Option<(u64, u32, u64)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub command: String,
    pub inputs: Vec<Input>,
    pub env: Vec<(String, Option<String>)>,
    pub fingerprint: String,
}

pub fn stamp(path: &Path) -> Option<(u64, u32, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.is_dir() {
        return newest_inside(path);
    }
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((since.as_secs(), since.subsec_nanos(), meta.len()))
}

fn newest_inside(dir: &Path) -> Option<(u64, u32, u64)> {
    let mut newest: Option<(u64, u32, u64)> = None;
    for file in files_under(dir) {
        if let Some(found) = stamp(&file) {
            newest = Some(match newest {
                Some(seen) if (seen.0, seen.1) >= (found.0, found.1) => seen,
                _ => found,
            });
        }
    }
    newest
}

pub fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') || name == "target" {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(entry.path()),
                Ok(kind) if kind.is_file() => files.push(entry.path()),
                _ => {}
            }
        }
    }
    files.sort();
    files
}

pub fn recorded(command: String, paths: Vec<PathBuf>, env_names: &[String], env: &dyn Fn(&str) -> Option<String>) -> Record {
    let inputs: Vec<Input> = paths.into_iter().map(|path| Input { stamp: stamp(&path), path }).collect();
    let env: Vec<(String, Option<String>)> = env_names.iter().map(|name| (name.clone(), env(name))).collect();
    let fingerprint = fingerprint_of(&command, &inputs, &env);
    Record { command, inputs, env, fingerprint }
}

fn fingerprint_of(command: &str, inputs: &[Input], env: &[(String, Option<String>)]) -> String {
    let mut parts = vec![command.to_string()];
    for input in inputs {
        parts.push(format!("{}={:?}", input.path.display(), input.stamp));
    }
    for (name, value) in env {
        parts.push(format!("{name}={value:?}"));
    }
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    hashed(&parts)
}

pub fn holds(record: &Record, command: &str, env: &dyn Fn(&str) -> Option<String>) -> bool {
    record.command == command
        && record.inputs.iter().all(|input| input.stamp.is_some() && stamp(&input.path) == input.stamp)
        && record.env.iter().all(|(name, value)| env(name) == *value)
}

pub fn load(path: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let inputs = value["inputs"]
        .as_array()?
        .iter()
        .map(|input| {
            let path = PathBuf::from(input["path"].as_str()?);
            let stamp = match &input["stamp"] {
                Value::Array(parts) => Some((parts.first()?.as_u64()?, parts.get(1)?.as_u64()? as u32, parts.get(2)?.as_u64()?)),
                _ => None,
            };
            Some(Input { path, stamp })
        })
        .collect::<Option<Vec<Input>>>()?;
    let env = value["env"]
        .as_array()?
        .iter()
        .map(|pair| Some((pair["name"].as_str()?.to_string(), pair["value"].as_str().map(str::to_string))))
        .collect::<Option<Vec<_>>>()?;
    Some(Record {
        command: value["command"].as_str()?.to_string(),
        inputs,
        env,
        fingerprint: value["fingerprint"].as_str()?.to_string(),
    })
}

pub fn save(path: &Path, record: &Record) -> Result<(), String> {
    let inputs: Vec<Value> = record
        .inputs
        .iter()
        .map(|input| {
            let stamp = match input.stamp {
                Some((secs, nanos, size)) => json!([secs, nanos, size]),
                None => Value::Null,
            };
            json!({ "path": input.path.display().to_string(), "stamp": stamp })
        })
        .collect();
    let env: Vec<Value> = record.env.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect();
    let value = json!({ "command": record.command, "inputs": inputs, "env": env, "fingerprint": record.fingerprint });
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, value.to_string()).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn dep_info(path: &Path, cwd: &Path) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut env: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(var) = line.strip_prefix("# env-dep:") {
            let name = var.split_once('=').map_or(var, |(name, _)| name);
            env.push(name.to_string());
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let Some(at) = line.find(": ") else { continue };
        for word in escaped_words(&line[at + 2..]) {
            let path = cwd.join(word);
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    env.sort();
    env.dedup();
    Ok((files, env))
}

fn escaped_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some(' ') => word.push(' '),
                Some(next) => {
                    word.push('\\');
                    word.push(next);
                }
                None => word.push('\\'),
            },
            ' ' => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            _ => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}
