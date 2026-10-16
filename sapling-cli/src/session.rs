use std::path::{Path, PathBuf};

use crate::sandbox::Paired;

pub const VERDICTS: &str = "verdicts.tsv";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub seed: String,
    pub claim: String,
    pub breaks: String,
    pub source: String,
    pub line: usize,
    pub verdict: String,
    pub reason: String,
    pub text: String,
}

impl Entry {
    pub fn note(&self) -> String {
        format!("{}\n\n{}\n", self.text.trim_end(), EVALUATES)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Walked {
    pub note: PathBuf,
    pub source: String,
    pub verdict: String,
    pub claim: String,
    pub seed: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    pub entries: Vec<Entry>,
}

impl Session {
    pub fn gather(paired: &[Paired<'_>], verdicts: &str) -> Session {
        let entries = paired
            .iter()
            .flat_map(|one| {
                let roots: Vec<String> = match one.seeds.len() {
                    1 => one.seeds.clone(),
                    _ => vec![one.seeds.join(" + ")],
                };
                roots.into_iter().map(move |seed| {
                    let (verdict, reason) = look_up(verdicts, &one.claim.name);
                    Entry {
                        seed,
                        claim: one.claim.name.clone(),
                        breaks: one.breaks[0].name.clone(),
                        source: one.claim.source.clone(),
                        line: one.claim.line,
                        verdict,
                        reason,
                        text: {
                            let mut out = one.claim.text.trim_end().to_string();
                            for b in &one.breaks {
                                out.push_str("\n\n");
                                out.push_str(b.text.trim_end());
                            }
                            out
                        },
                    }
                })
            })
            .collect();
        Session { entries }
    }

    pub fn write(&self, dir: &Path) -> Result<Vec<PathBuf>, String> {
        let _ = std::fs::remove_dir_all(dir);
        let pristine = dir.join("as-found");
        std::fs::create_dir_all(&pristine).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut written = Vec::new();
        let mut index = String::new();
        let plot = dir.join(PLOT_NOTE);
        std::fs::write(&plot, format!("{TREES}\n"))
            .map_err(|e| format!("{}: {e}", plot.display()))?;
        std::fs::write(pristine.join(PLOT_NOTE), format!("{TREES}\n"))
            .map_err(|e| format!("{}: {e}", pristine.display()))?;
        index.push_str(&format!("{PLOT_NOTE}\t\tplot\tthe plot\t\t\n"));
        written.push(plot);
        for (at, entry) in self.entries.iter().enumerate() {
            let (landing, line) = put(dir, at + 1, entry)?;
            index.push_str(&line);
            written.push(landing);
        }
        std::fs::write(dir.join("index.tsv"), index)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(written)
    }

    pub fn append(dir: &Path, entry: &Entry) -> Result<PathBuf, String> {
        let at = dir.join("index.tsv");
        let index = std::fs::read_to_string(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        let (landing, line) = put(dir, index.lines().count(), entry)?;
        std::fs::write(&at, format!("{index}{line}")).map_err(|e| format!("{}: {e}", at.display()))?;
        Ok(landing)
    }

    pub fn read(dir: &Path) -> Result<Vec<Walked>, String> {
        let index = std::fs::read_to_string(dir.join("index.tsv"))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(index
            .lines()
            .filter_map(|line| {
                let mut c = line.splitn(6, '\t');
                let name = c.next()?;
                Some(Walked {
                    note: dir.join(name),
                    source: c.next()?.to_string(),
                    verdict: c.next().unwrap_or("not run").to_string(),
                    claim: c.next().unwrap_or_default().to_string(),
                    seed: c.next().unwrap_or_default().to_string(),
                    reason: c.next().unwrap_or_default().to_string(),
                })
            })
            .collect())
    }

    pub fn settled(&self) -> usize {
        self.entries.iter().filter(|e| e.verdict == "passed").count()
    }
}

fn put(dir: &Path, number: usize, entry: &Entry) -> Result<(PathBuf, String), String> {
    let name = format!("{number:03}-{}.md", entry.claim);
    let landing = dir.join(&name);
    let note = entry.note();
    std::fs::write(&landing, &note).map_err(|e| format!("{}: {e}", landing.display()))?;
    let pristine = dir.join("as-found").join(&name);
    std::fs::write(&pristine, &note).map_err(|e| format!("{}: {e}", pristine.display()))?;
    let reason: String = entry
        .reason
        .chars()
        .map(|c| if c.is_control() || c == '\t' { ' ' } else { c })
        .collect();
    let line = format!("{name}\t{}\t{}\t{}\t{}\t{reason}\n", entry.source, entry.verdict, entry.claim, entry.seed);
    Ok((landing, line))
}

fn look_up(verdicts: &str, claim: &str) -> (String, String) {
    for line in verdicts.lines() {
        let mut columns = line.split('\t');
        if columns.next() == Some(claim) {
            let verdict = columns.next().unwrap_or("not run").to_string();
            let reason = columns.next().unwrap_or("").to_string();
            return (verdict, reason);
        }
    }
    ("not run".to_string(), String::new())
}

pub const EVALUATES: &str = "/= test";
pub const TREES: &str = "/=\\ structure";
pub const PLOT_NOTE: &str = "000-the-plot.md";

pub fn block(note: &str) -> Option<String> {
    let at = note.lines().position(|l| l.trim() == EVALUATES)?;
    let body: String = note.lines().take(at).collect::<Vec<_>>().join("\n");
    let body = body.trim_end();
    (!body.is_empty()).then(|| body.to_string())
}

pub fn evaluates_at(note: &str) -> Option<usize> {
    note.lines().position(|l| l.trim() == EVALUATES)
}

pub fn splice(source: &str, was: &str, now: &str) -> Result<String, String> {
    let was = was.trim_end();
    let at = source
        .find(was)
        .ok_or_else(|| "the source moved under the session; re-run to pick it up".to_string())?;
    if source[at + was.len()..].contains(was) {
        return Err("that text appears twice in the file, so there is no telling which to replace"
            .to_string());
    }
    let mut out = String::with_capacity(source.len());
    out.push_str(&source[..at]);
    out.push_str(now.trim_end());
    out.push_str(&source[at + was.len()..]);
    Ok(out)
}

impl Entry {
    pub fn save(&self, note: &str) -> Result<(), String> {
        let edited = block(note)
            .ok_or_else(|| "the note holds no ```rust block to write back".to_string())?;
        let source = std::fs::read_to_string(&self.source)
            .map_err(|e| format!("{}: {e}", self.source))?;
        let next = splice(&source, &self.text, &edited)?;
        std::fs::write(&self.source, next).map_err(|e| format!("{}: {e}", self.source))
    }
}
