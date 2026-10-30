use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct ModuleRegistry {
    /// top-level name -> filesystem root.
    top: HashMap<String, PathBuf>,
    /// (top-level name, sub-namespace name) -> override path.
    sub: HashMap<(String, String), PathBuf>,
}

impl ModuleRegistry {
    pub fn new() -> Self { Self::default() }

    /// registers a top-level name.
    pub fn add<P: Into<PathBuf>>(&mut self, name: &str, path: P) {
        self.top.insert(name.to_string(), path.into());
    }

    /// registers a sub-namespace path override.
    pub fn add_sub<P: Into<PathBuf>>(&mut self, parent: &str, name: &str, path: P) {
        self.sub.insert((parent.to_string(), name.to_string()), path.into());
    }

    /// resolves a use path through the registry.
    pub fn resolve(&self, segments: &[&str]) -> Option<PathBuf> {
        if segments.is_empty() { return None; }
        let top_name = segments[0];
        let top_path = self.top.get(top_name)?;
        if segments.len() == 1 {
            return Some(top_path.clone());
        }
        let sub_name = segments[1];
        let mut root = match self.sub.get(&(top_name.to_string(), sub_name.to_string())) {
            Some(p) => p.clone(),
            None => {
                let mut p = top_path.clone();
                p.push(sub_name);
                p
            }
        };
        for seg in &segments[2..] {
            root.push(seg);
        }
        Some(root)
    }

    pub fn has_sub(&self, parent: &str, name: &str) -> bool {
        self.sub.contains_key(&(parent.to_string(), name.to_string()))
    }

    pub fn list_top(&self) -> Vec<(String, PathBuf)> {
        let mut out: Vec<(String, PathBuf)> = self.top.iter()
            .map(|(k, v)| (k.clone(), v.clone())).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    pub fn list_sub(&self) -> Vec<(String, String, PathBuf)> {
        let mut out: Vec<(String, String, PathBuf)> = self.sub.iter()
            .map(|((p, n), v)| (p.clone(), n.clone(), v.clone())).collect();
        out.sort_by(|a, b| (a.0.as_str(), a.1.as_str()).cmp(&(b.0.as_str(), b.1.as_str())));
        out
    }

    /// registers immediate sub-directories as top-level names.
    pub fn scan_dir(&mut self, dir: &Path) -> std::io::Result<usize> {
        let mut count = 0;
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let is_cord = path.extension().and_then(|e| e.to_str()) == Some("cord");
            if !entry.file_type()?.is_dir() && !is_cord { continue; }
            let Some(name) = path.file_stem().and_then(|n| n.to_str()) else { continue };
            if name.starts_with('.') { continue; }
            self.add(name, dir.join(name));
            count += 1;
        }
        Ok(count)
    }
}
