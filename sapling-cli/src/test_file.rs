use std::path::{Path, PathBuf};

pub const EXTENSION: &str = "b";

pub struct TestFile {
    pub path: PathBuf,
    pub text: String,
    pub rust: Vec<Numbered>,
    pub preamble: Vec<Numbered>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Numbered {
    pub line: usize,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Seed,
    Branch,
}

impl TestFile {
    pub fn text_of(&self, block: &Block) -> String {
        self.text.lines().skip(block.line - 1).take(block.end + 1 - block.line).collect::<Vec<_>>().join("\n")
    }
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Seed => "seed",
            Kind::Branch => "branch",
        }
    }
}

#[derive(Debug)]
pub struct Block {
    pub kind: Kind,
    pub line: usize,
    pub end: usize,
    pub targets: Vec<String>,
    pub aliases: Vec<String>,
    pub body: Vec<Entry>,
}

#[derive(Debug)]
pub enum Entry {
    Statement(Numbered),
    Check(Check),
    Block(Block),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub line: usize,
    pub making: bool,
    pub expr: String,
    pub when: Option<String>,
}

pub fn read(path: &Path) -> Result<TestFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text, path)
}

pub fn parse(text: &str, path: &Path) -> Result<TestFile, String> {
    let mut reader = Reader { lines: text.lines().collect(), at: 0, path };
    reader.file()
}

struct Reader<'a> {
    lines: Vec<&'a str>,
    at: usize,
    path: &'a Path,
}

struct Header {
    kind: Kind,
    targets: Vec<String>,
    aliases: Vec<String>,
}

const FENCE_OPEN: &str = "```rust";
const FENCE_CLOSE: &str = "```";

impl Reader<'_> {
    fn refused(&self, line: usize, why: &str) -> String {
        format!("{}:{line}: {why}", self.path.display())
    }

    fn here(&self) -> Option<&str> {
        self.lines.get(self.at).map(|line| line.trim())
    }

    fn file(&mut self) -> Result<TestFile, String> {
        let mut rust = Vec::new();
        let mut preamble = Vec::new();
        let mut blocks = Vec::new();
        while let Some(line) = self.here() {
            let number = self.at + 1;
            if line.is_empty() {
                self.at += 1;
                continue;
            }
            if line == FENCE_OPEN {
                rust.push(self.fence()?);
                continue;
            }
            if let Some(header) = self.header(line, number)? {
                blocks.push(self.block(header)?);
                continue;
            }
            if line == "}" {
                return Err(self.refused(number, "this `}` closes nothing"));
            }
            if check_word(line).is_some() {
                return Err(self.refused(number, "a `make` or `break` belongs inside a `seed` or a `branch`"));
            }
            preamble.push(self.statement()?);
        }
        Ok(TestFile { path: self.path.to_path_buf(), text: self.lines.join("\n"), rust, preamble, blocks })
    }

    fn fence(&mut self) -> Result<Numbered, String> {
        let opened = self.at + 1;
        self.at += 1;
        let mut body = Vec::new();
        while let Some(line) = self.lines.get(self.at) {
            self.at += 1;
            if line.trim() == FENCE_CLOSE {
                return Ok(Numbered { line: opened + 1, text: body.join("\n") });
            }
            body.push(*line);
        }
        Err(self.refused(opened, "this ```rust block never closes"))
    }

    fn header(&self, line: &str, number: usize) -> Result<Option<Header>, String> {
        let (kind, rest) = match line.split_once(' ') {
            Some(("seed", rest)) => (Kind::Seed, rest),
            Some(("branch", rest)) => (Kind::Branch, rest),
            _ => return Ok(None),
        };
        let Some(rest) = rest.trim().strip_suffix('{') else {
            return Err(self.refused(number, &format!("a `{}` line ends in `{{`", kind.word())));
        };
        let (named, aliased) = match top_level_split(rest.trim(), " as ", true) {
            Some((named, aliased)) => (named.trim(), Some(aliased.trim())),
            None => (rest.trim(), None),
        };
        let targets = match kind {
            Kind::Seed => vec![named.to_string()],
            Kind::Branch => self.listed(named, number)?,
        };
        let aliases = match (kind, aliased) {
            (_, None) => targets.iter().map(|t| last_name(t)).collect(),
            (Kind::Seed, Some(alias)) => vec![alias.to_string()],
            (Kind::Branch, Some(aliases)) => self.listed(aliases, number)?,
        };
        if targets.iter().any(|t| t.is_empty()) {
            return Err(self.refused(number, &format!("this `{}` names no function", kind.word())));
        }
        if kind == Kind::Branch && targets.len() < 2 {
            return Err(self.refused(number, "a `branch` joins two or more functions"));
        }
        if aliases.len() != targets.len() {
            return Err(self.refused(
                number,
                &format!("this `branch` joins {} functions and names {} after `as`", targets.len(), aliases.len()),
            ));
        }
        if let Some(bad) = aliases.iter().find(|a| !is_name(a)) {
            return Err(self.refused(number, &format!("`{bad}` is not a name a test can call")));
        }
        Ok(Some(Header { kind, targets, aliases }))
    }

    fn listed(&self, list: &str, number: usize) -> Result<Vec<String>, String> {
        let Some(inside) = list.strip_prefix('[').and_then(|l| l.strip_suffix(']')) else {
            return Err(self.refused(number, "a `branch` lists what it joins in `[` `]`, as in `branch [first, second] as [a, b] {`"));
        };
        Ok(top_level_parts(inside, ',').into_iter().map(|part| part.trim().to_string()).collect())
    }

    fn block(&mut self, header: Header) -> Result<Block, String> {
        let opened = self.at + 1;
        self.at += 1;
        let mut body = Vec::new();
        while let Some(line) = self.here() {
            let number = self.at + 1;
            if line.is_empty() {
                self.at += 1;
                continue;
            }
            if line == "}" {
                self.at += 1;
                return Ok(Block { kind: header.kind, line: opened, end: number, targets: header.targets, aliases: header.aliases, body });
            }
            if line == FENCE_OPEN {
                return Err(self.refused(number, "a ```rust block goes at the top of the file, outside every `seed` and `branch`"));
            }
            if let Some(nested) = self.header(line, number)? {
                body.push(Entry::Block(self.block(nested)?));
                continue;
            }
            if let Some(making) = check_word(line) {
                body.push(Entry::Check(self.check(making)?));
                continue;
            }
            body.push(Entry::Statement(self.statement()?));
        }
        Err(self.refused(opened, &format!("this `{}` never closes", header.kind.word())))
    }

    fn statement(&mut self) -> Result<Numbered, String> {
        let first = self.at + 1;
        let mut text = String::new();
        while let Some(line) = self.lines.get(self.at) {
            self.at += 1;
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(line.trim_end());
            if open_depth(&text) == 0 {
                return Ok(Numbered { line: first, text: text.trim().to_string() });
            }
        }
        Err(self.refused(first, "this line opens a bracket that never closes"))
    }

    fn check(&mut self, making: bool) -> Result<Check, String> {
        let statement = self.statement()?;
        let word = if making { "make" } else { "break" };
        let rest = statement.text[word.len()..].trim();
        let (expr, when) = match top_level_split(rest, " when ", false) {
            Some((expr, when)) => (expr.trim(), Some(when.trim().to_string())),
            None => (rest, None),
        };
        if expr.is_empty() {
            return Err(self.refused(statement.line, &format!("`{word}` needs something to check")));
        }
        if when.as_ref().is_some_and(|w| w.is_empty()) {
            return Err(self.refused(statement.line, "`when` needs the value to compare with"));
        }
        Ok(Check { line: statement.line, making, expr: expr.to_string(), when })
    }
}

fn check_word(line: &str) -> Option<bool> {
    match line.split_once(|c: char| c.is_whitespace()).map(|(word, _)| word).unwrap_or(line) {
        "make" => Some(true),
        "break" => Some(false),
        _ => None,
    }
}

fn last_name(target: &str) -> String {
    target.rsplit("::").next().unwrap_or(target).trim().to_string()
}

fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_') && chars.all(|c| c.is_alphanumeric() || c == '_')
}

fn open_depth(text: &str) -> i64 {
    let mut depth = 0i64;
    let mut quoted = false;
    let mut escaped = false;
    for c in text.chars() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
    }
    depth + i64::from(quoted)
}

fn top_level_positions(text: &str, angles: bool) -> Vec<(usize, bool)> {
    let mut out = Vec::with_capacity(text.len());
    let mut depth = 0i64;
    let mut quoted = false;
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        if quoted {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => quoted = false,
                _ => {}
            }
            out.push((at, false));
            continue;
        }
        match c {
            '"' => quoted = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '<' if angles => depth += 1,
            '>' if angles => depth -= 1,
            _ => {}
        }
        out.push((at, depth == 0 && !quoted));
    }
    out
}

fn top_level_split<'t>(text: &'t str, by: &str, angles: bool) -> Option<(&'t str, &'t str)> {
    let positions = top_level_positions(text, angles);
    positions
        .iter()
        .find(|(at, open)| *open && text[*at..].starts_with(by))
        .map(|(at, _)| (&text[..*at], &text[*at + by.len()..]))
}

fn top_level_parts(text: &str, by: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut from = 0;
    for (at, open) in top_level_positions(text, true) {
        if open && text[at..].starts_with(by) {
            parts.push(&text[from..at]);
            from = at + by.len_utf8();
        }
    }
    parts.push(&text[from..]);
    parts
}
