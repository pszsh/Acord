use acord_core::doc::{classify_document, LineKind};

const NOTE: &str = "struct Note";
const DYNAMIC: &str = "a64";

#[derive(Clone, PartialEq, Debug)]
struct Kinded {
    name: String,
    params: Vec<String>,
    kinds: Vec<Vec<String>>,
}

fn camel(text: &str) -> String {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
        })
        .collect()
}

fn split_top(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut part = String::new();
    for c in text.chars() {
        match c {
            '(' | '<' | '[' => depth += 1,
            ')' | '>' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(part.trim().to_string());
                part.clear();
                continue;
            }
            _ => {}
        }
        part.push(c);
    }
    if !part.trim().is_empty() {
        parts.push(part.trim().to_string());
    }
    parts
}

fn identifier(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| c.is_alphanumeric() || c == '_')
        && !text.starts_with(|c: char| c.is_ascii_digit())
}

impl Kinded {
    fn shape(&self) -> String {
        format!("{}Kind", camel(&self.name))
    }

    fn args(&self) -> String {
        format!("{}Args", camel(&self.name))
    }

    fn kind(&self, types: &[String]) -> String {
        format!("{}{}", camel(&self.name), types.iter().map(|ty| camel(ty)).collect::<String>())
    }

    fn typed(&self, types: &[String]) -> String {
        self.params.iter().zip(types).map(|(param, ty)| format!("{param}: {ty}")).collect::<Vec<_>>().join(", ")
    }

    fn header(&self) -> String {
        let named: Vec<String> = std::iter::once("()".to_string()).chain(self.kinds.iter().map(|types| self.kind(types))).collect();
        format!("impl({}) {} for Note {{", named.join(", "), self.shape())
    }

    fn above(&self, first: bool) -> Vec<String> {
        let mut lines = Vec::new();
        if first {
            lines.push(NOTE.to_string());
        }
        lines.push(format!("trait {} {{", self.shape()));
        lines.push(format!("    fn {}({})", self.name, self.params.join(", ")));
        lines.push("}".to_string());
        for types in &self.kinds {
            lines.push(format!("kind {} for {} {{", self.kind(types), self.shape()));
            lines.push(format!("    fn {}({})", self.name, self.typed(types)));
            lines.push("}".to_string());
        }
        lines.push(self.header());
        lines
    }

    fn arguments(&self, types: &[String]) -> String {
        match types {
            [one] => one.clone(),
            many => format!("({})", many.join(", ")),
        }
    }

    fn forwarded(&self) -> String {
        match self.params.len() {
            1 => "self".to_string(),
            n => (0..n).map(|i| format!("self.{i}")).collect::<Vec<_>>().join(", "),
        }
    }

    fn routed(&self, types: &[String], shape: String) -> [String; 3] {
        [
            format!("impl {} for {} {{", self.args(), self.arguments(types)),
            format!("    fn call(self) {{ <Note as {shape}>::{}({}) }}", self.name, self.forwarded()),
            "}".to_string(),
        ]
    }

    fn dispatcher(&self) -> String {
        match self.params.as_slice() {
            [one] => format!("fn {}<A0: {}>({one}: A0) {{ {one}.call() }}", self.name, self.args()),
            params => {
                let generics: Vec<String> = (0..params.len()).map(|i| format!("A{i}")).collect();
                let typed: Vec<String> = params.iter().zip(&generics).map(|(param, ty)| format!("{param}: {ty}")).collect();
                format!(
                    "fn {}<{}>({}) where ({}): {} {{ ({}).call() }}",
                    self.name,
                    generics.join(", "),
                    typed.join(", "),
                    generics.join(", "),
                    self.args(),
                    params.join(", "),
                )
            }
        }
    }

    fn below(&self) -> Vec<String> {
        let mut lines = vec!["}".to_string(), format!("trait {} {{", self.args()), "    fn call(self)".to_string(), "}".to_string()];
        lines.extend(self.routed(&vec![DYNAMIC.to_string(); self.params.len()], self.shape()));
        for types in &self.kinds {
            lines.extend(self.routed(types, format!("{}<{}>", self.shape(), self.kind(types))));
        }
        lines.push(self.dispatcher());
        lines
    }
}

/// name, bare parameters and trailing text of a call-shaped signature
fn signature(text: &str) -> Option<(String, Vec<String>, &str)> {
    let open = text.find('(')?;
    let name = &text[..open];
    let mut depth = 0;
    let close = text[open..].char_indices().find_map(|(at, c)| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        (depth == 0).then_some(open + at)
    })?;
    identifier(name).then(|| (name.to_string(), split_top(&text[open + 1..close]), &text[close + 1..]))
}

/// line closing the function that opens at start
fn function_end(lines: &[&str], start: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut opened = false;
    for (i, line) in lines.iter().enumerate().skip(start) {
        let mut in_string = false;
        let mut previous = ' ';
        for c in line.chars() {
            match c {
                '"' if previous != '\\' => in_string = !in_string,
                '/' if !in_string && previous == '/' => break,
                '{' if !in_string => {
                    depth += 1;
                    opened = true;
                }
                '}' if !in_string => depth -= 1,
                _ => {}
            }
            previous = c;
        }
        if opened && depth == 0 {
            return Some(i);
        }
    }
    None
}

#[derive(Debug)]
struct Wrapper {
    kinded: Kinded,
    first: bool,
    start: usize,
    function: usize,
    end: usize,
}

impl Wrapper {
    fn lines(&self, lines: &[&str]) -> Vec<usize> {
        let close = function_end(lines, self.function).expect("a recognised wrapper holds a whole function");
        (self.start..self.function).chain(close + 1..self.end).collect()
    }
}

fn read_kinded(lines: &[&str], at: usize) -> Option<(Kinded, usize)> {
    let shape = lines[at].strip_prefix("trait ")?.strip_suffix("Kind {")?;
    let (name, params, _) = signature(lines.get(at + 1)?.strip_prefix("    fn ")?)?;
    if camel(&name) != shape || lines.get(at + 2) != Some(&"}") {
        return None;
    }
    let mut kinds = Vec::new();
    let mut next = at + 3;
    while lines.get(next).is_some_and(|line| line.starts_with("kind ")) {
        let (_, typed, _) = signature(lines.get(next + 1)?.strip_prefix("    fn ")?)?;
        kinds.push(typed.iter().map(|param| param.split_once(": ").map(|(_, ty)| ty.to_string())).collect::<Option<Vec<_>>>()?);
        next += 3;
    }
    Some((Kinded { name, params, kinds }, next + 1))
}

fn recognized(lines: &[&str]) -> Vec<Wrapper> {
    let mut wrappers = Vec::new();
    for at in 0..lines.len() {
        let Some((kinded, function)) = read_kinded(lines, at) else { continue };
        let first = at > 0 && lines[at - 1] == NOTE;
        let start = if first { at - 1 } else { at };
        let above = kinded.above(first);
        if lines.get(start..function).is_none_or(|actual| actual != above.as_slice()) {
            continue;
        }
        if !lines.get(function).is_some_and(|line| line.starts_with(&format!("fn {}(", kinded.name))) {
            continue;
        }
        let Some(close) = function_end(lines, function) else { continue };
        let below = kinded.below();
        let end = close + 1 + below.len();
        if lines.get(close + 1..end).is_none_or(|actual| actual != below.as_slice()) {
            continue;
        }
        wrappers.push(Wrapper { kinded, first, start, function, end });
    }
    wrappers
}

/// indices of the kind lines written around a note's functions
pub(super) fn kind_lines(lines: &[&str]) -> Vec<usize> {
    recognized(lines).iter().flat_map(|wrapper| wrapper.lines(lines)).collect()
}

fn calls(line: &str, name: &str) -> bool {
    let called = format!("{name}(");
    line.match_indices(&called).any(|(at, _)| {
        !line[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
    })
}

struct Target {
    function: usize,
    name: String,
    params: Vec<String>,
}

fn targets(lines: &[&str], written: &[usize]) -> Vec<Target> {
    let kinds = classify_document(&super::written::blanked(&lines.join("\n"), written));
    let evaluated: Vec<&str> = (0..lines.len())
        .filter(|&i| kinds.get(i).is_some_and(|line| line.kind == LineKind::Eval))
        .map(|i| lines[i])
        .collect();
    (0..lines.len())
        .filter(|&i| kinds.get(i).is_some_and(|line| line.kind == LineKind::Cordial && !line.nested))
        .filter_map(|function| {
            let (name, params, rest) = signature(lines[function].strip_prefix("fn ")?)?;
            let bare = !params.is_empty() && params.iter().all(|param| identifier(param) && param != "self");
            let called = evaluated.iter().any(|line| calls(line, &name));
            (bare && called && rest.trim_start().starts_with('{')).then_some(Target { function, name, params })
        })
        .collect()
}

/// Args trait and argument types named by a missing-kind error
fn wanted(message: &str) -> Option<(String, Vec<String>)> {
    let bound = message.strip_prefix("the trait bound `")?.strip_suffix("` is not satisfied")?;
    let (types, args) = bound.rsplit_once(": ")?;
    let args = args.strip_suffix("Args").map(|_| args.to_string())?;
    let types = match types.strip_prefix('(').and_then(|inner| inner.strip_suffix(')')) {
        Some(inner) => split_top(inner),
        None => vec![types.to_string()],
    };
    Some((args, types))
}

pub(super) fn wanted_from(message: &str) -> Option<(String, Vec<String>)> {
    wanted(message)
}

pub(super) struct Rekind {
    pub(super) removed: Vec<usize>,
    pub(super) above: Vec<(usize, String)>,
    pub(super) below: Vec<(usize, String)>,
}

/// kind lines to remove and insert for the kinds asked
pub(super) fn rekinded(lines: &[&str], written: &[usize], asked: &[(String, Vec<String>)]) -> Rekind {
    let wrappers = recognized(lines);
    let targets = targets(lines, written);
    let mut fresh = Vec::new();
    for (index, target) in targets.iter().enumerate() {
        let existing = wrappers.iter().find(|wrapper| wrapper.function == target.function);
        let mut kinded = Kinded { name: target.name.clone(), params: target.params.clone(), kinds: Vec::new() };
        if let Some(existing) = existing.filter(|existing| existing.kinded.params == kinded.params) {
            kinded.kinds = existing.kinded.kinds.clone();
        }
        for (args, types) in asked {
            if *args == kinded.args() && types.len() == kinded.params.len() && !kinded.kinds.contains(types) {
                kinded.kinds.push(types.clone());
            }
        }
        fresh.push((target.function, kinded, index == 0));
    }
    let unchanged = fresh.len() == wrappers.len()
        && fresh.iter().zip(&wrappers).all(|((function, kinded, first), wrapper)| {
            *function == wrapper.function && *kinded == wrapper.kinded && *first == wrapper.first
        });
    if unchanged {
        return Rekind { removed: Vec::new(), above: Vec::new(), below: Vec::new() };
    }
    let mut rekind = Rekind {
        removed: wrappers.iter().flat_map(|wrapper| wrapper.lines(lines)).collect(),
        above: Vec::new(),
        below: Vec::new(),
    };
    for (function, kinded, first) in fresh {
        let Some(close) = function_end(lines, function) else { continue };
        rekind.above.extend(kinded.above(first).into_iter().map(|line| (function, line)));
        rekind.below.extend(kinded.below().into_iter().map(|line| (close + 1, line)));
    }
    rekind
}

/// module text with kind lines rewritten for asks shaped Args: type, type
pub fn kinds_written(module: &str, asked: &[&str]) -> String {
    let lines: Vec<&str> = module.split('\n').collect();
    let asked: Vec<(String, Vec<String>)> = asked
        .iter()
        .filter_map(|ask| ask.split_once(": ").map(|(args, types)| (args.to_string(), split_top(types))))
        .collect();
    let rekind = rekinded(&lines, &kind_lines(&lines), &asked);
    let mut out = Vec::new();
    for i in 0..=lines.len() {
        out.extend(rekind.below.iter().filter(|(at, _)| *at == i).map(|(_, line)| line.clone()));
        out.extend(rekind.above.iter().filter(|(at, _)| *at == i).map(|(_, line)| line.clone()));
        if let Some(line) = lines.get(i).filter(|_| !rekind.removed.contains(&i)) {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

/// Args trait and argument types a missing-kind error names, empty when none
pub fn kind_asked(message: &str) -> Vec<String> {
    wanted(message).map(|(args, types)| std::iter::once(args).chain(types).collect()).unwrap_or_default()
}
