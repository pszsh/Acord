use std::path::Path;

pub const DECLARED: &str = "prepare";

pub struct Carried(Vec<(String, String)>);

impl Carried {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn holds(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| k == key)
    }

    pub fn pairs(&self) -> &[(String, String)] {
        &self.0
    }

    pub fn onto(&self, building: &mut std::process::Command) {
        building.env_clear();
        for (k, v) in &self.0 {
            building.env(k, v);
        }
    }
}

impl std::fmt::Debug for Carried {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Carried({} settings)", self.0.len())
    }
}

pub fn declared(stage: &Path) -> Option<String> {
    let text = std::fs::read_to_string(stage.join(DECLARED)).ok()?;
    let said = text.trim().to_string();
    (!said.is_empty()).then_some(said)
}

pub fn run(plot: &Path, said: &str) -> Result<Carried, String> {
    let shell = format!("set -e\ncd {}\n{said}\nenv -0", shell_word(plot));
    let ran = std::process::Command::new("bash")
        .arg("-lc")
        .arg(&shell)
        .output()
        .map_err(|e| format!("the plot could not be prepared: {e}"))?;
    if !ran.status.success() {
        return Err(String::from_utf8_lossy(&ran.stderr).trim_end().to_string());
    }
    Ok(Carried(carried(&String::from_utf8_lossy(&ran.stdout))))
}

fn carried(out: &str) -> Vec<(String, String)> {
    out.split('\0')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn shell_word(at: &Path) -> String {
    format!("'{}'", at.display().to_string().replace('\'', r"'\''"))
}
