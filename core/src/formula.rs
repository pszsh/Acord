use std::collections::{BTreeMap, BTreeSet};

use crate::cells::{display_addr, parse_cell_address};

pub const SIGIL: &str = "/=";

const TOTALS: [(&str, &str); 5] = [
    ("sum", "fn sum(cells: &[a64]) -> a64 {\n    let mut total: a64 = 0\n    for &cell in cells {\n        total = total + cell\n    }\n    total\n}\n"),
    ("count", "fn count(cells: &[a64]) -> a64 {\n    a64::Int(cells.len() as i64)\n}\n"),
    ("avg", "fn avg(cells: &[a64]) -> a64 {\n    let mut total: a64 = 0\n    for &cell in cells {\n        total = total + cell\n    }\n    total / a64::Int(cells.len() as i64)\n}\n"),
    ("min", "fn min(cells: &[a64]) -> a64 {\n    let mut least = cells[0]\n    for &cell in cells {\n        if cell < least { least = cell }\n    }\n    least\n}\n"),
    ("max", "fn max(cells: &[a64]) -> a64 {\n    let mut most = cells[0]\n    for &cell in cells {\n        if cell > most { most = cell }\n    }\n    most\n}\n"),
];

#[derive(Debug, Clone, Default)]
pub struct Sheet {
    pub names: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Cell {
    pub sheet: usize,
    pub col: u32,
    pub row: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Program {
    pub code: String,
    pub lines: Vec<(usize, Cell)>,
    pub refused: Vec<(Cell, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Text(String),
    One(Cell),
    Many(Vec<Cell>),
}

struct Formula {
    pieces: Vec<Piece>,
    called: BTreeSet<String>,
}

impl Sheet {
    fn raw(&self, col: u32, row: u32) -> Option<&str> {
        self.rows.get(row as usize)?.get(col as usize).map(|cell| cell.trim())
    }
}

fn formula_in(raw: &str) -> Option<&str> {
    raw.strip_prefix(SIGIL).map(str::trim)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word(text: &str) -> &str {
    &text[..text.find(|c| !is_word(c)).unwrap_or(text.len())]
}

type At = (u32, u32);

fn address(text: &str) -> Option<(At, usize)> {
    let word = word(text);
    let letters = word.trim_end_matches(|c: char| c.is_ascii_digit());
    let written = !letters.is_empty() && letters.chars().all(|c| c.is_ascii_uppercase());
    written.then(|| parse_cell_address(word)).flatten().map(|at| (at, word.len()))
}

fn span(text: &str) -> Option<(At, Option<At>, usize)> {
    let (from, len) = address(text)?;
    match text[len..].strip_prefix(':').and_then(address) {
        Some((to, more)) => Some((from, Some(to), len + 1 + more)),
        None => Some((from, None, len)),
    }
}

fn covered(sheets: &[Sheet], sheet: usize, from: (u32, u32), to: (u32, u32)) -> Vec<Cell> {
    let (left, right) = (from.0.min(to.0), from.0.max(to.0));
    let (top, bottom) = (from.1.min(to.1), from.1.max(to.1));
    let rows = &sheets[sheet].rows;
    rows.iter()
        .enumerate()
        .map(|(row, cells)| (row as u32, cells.len() as u32))
        .filter(|(row, _)| (top..=bottom).contains(row))
        .flat_map(|(row, width)| (left..width.min(right.saturating_add(1))).map(move |col| Cell { sheet, col, row }))
        .collect()
}

fn spanned(sheets: &[Sheet], sheet: usize, from: (u32, u32), to: Option<(u32, u32)>) -> Piece {
    match to {
        Some(to) => Piece::Many(covered(sheets, sheet, from, to)),
        None => Piece::One(Cell { sheet, col: from.0, row: from.1 }),
    }
}

fn quoted(text: &str) -> usize {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

fn table_named(text: &str) -> (String, usize) {
    let mut len = word(text).len();
    while let Some(rest) = text[len..].strip_prefix("::") {
        let next = word(rest).len();
        if next == 0 {
            break;
        }
        len += 2 + next;
    }
    (text[..len].to_lowercase(), len)
}

fn read(formula: &str, sheets: &[Sheet], here: usize) -> Result<Formula, String> {
    if formula.is_empty() {
        return Err("empty formula".to_string());
    }
    let mut pieces = Vec::new();
    let mut called = BTreeSet::new();
    let mut text = String::new();
    let mut at = 0;
    while let Some(c) = formula[at..].chars().next() {
        let rest = &formula[at..];
        let after_name = text.ends_with('.') || text.ends_with("::");
        let (piece, len) = match c {
            '"' => {
                let len = quoted(rest);
                text.push_str(&rest[..len]);
                at += len;
                continue;
            }
            '@' => {
                let (name, len) = table_named(&rest[1..]);
                let sheet = sheets
                    .iter()
                    .position(|sheet| sheet.names.contains(&name))
                    .ok_or_else(|| format!("there is no table named {}", &rest[1..=len]))?;
                match rest[1 + len..].strip_prefix(':').and_then(span) {
                    Some((from, to, more)) => (spanned(sheets, sheet, from, to), 2 + len + more),
                    None => (Piece::Many(covered(sheets, sheet, (0, 0), (u32::MAX, u32::MAX))), 1 + len),
                }
            }
            c if is_word(c) => match span(rest).filter(|(_, _, len)| !after_name && !rest[*len..].starts_with(['(', '!'])) {
                Some((from, to, len)) => (spanned(sheets, here, from, to), len),
                None => {
                    let word = word(rest);
                    let is_name = !c.is_ascii_digit() && !after_name;
                    if is_name {
                        called.insert(word.to_string());
                    }
                    text.push_str(word);
                    at += word.len();
                    continue;
                }
            },
            other => {
                text.push(other);
                at += other.len_utf8();
                continue;
            }
        };
        pieces.push(Piece::Text(std::mem::take(&mut text)));
        pieces.push(piece);
        at += len;
    }
    pieces.push(Piece::Text(text));
    Ok(Formula { pieces, called })
}

fn number(raw: &str) -> Option<String> {
    let value = raw.parse::<f64>().ok().filter(|n| n.is_finite())?;
    Some(match raw.parse::<i64>() {
        Ok(whole) => whole.to_string(),
        Err(_) => format!("{value:?}"),
    })
}

fn name(cell: Cell) -> String {
    format!("cell_{}_{}_{}", cell.sheet, cell.col, cell.row)
}

struct Writer<'a> {
    sheets: &'a [Sheet],
    left_out: &'a BTreeMap<Cell, String>,
    done: BTreeMap<Cell, Result<(), String>>,
    open: Vec<Cell>,
    body: Vec<(String, Cell)>,
    called: BTreeSet<String>,
}

impl Writer<'_> {
    fn raw(&self, cell: Cell) -> &str {
        self.sheets[cell.sheet].raw(cell.col, cell.row).unwrap_or("")
    }

    /// writes the cell and every cell it reads, in the order they can be worked out
    fn wrote(&mut self, cell: Cell) -> Result<(), String> {
        if let Some(done) = self.done.get(&cell) {
            return done.clone();
        }
        if self.open.contains(&cell) {
            return Err("cycle".to_string());
        }
        self.open.push(cell);
        let written = self.write(cell);
        self.open.pop();
        self.done.insert(cell, written.clone());
        written
    }

    fn write(&mut self, cell: Cell) -> Result<(), String> {
        if let Some(why) = self.left_out.get(&cell) {
            return Err(why.clone());
        }
        let raw = self.raw(cell).to_string();
        let Some(written) = formula_in(&raw) else {
            let value = match number(&raw) {
                Some(number) => format!("let {}: a64 = {number}", name(cell)),
                None => format!("let {} = {raw:?}", name(cell)),
            };
            self.body.push((value, cell));
            return Ok(());
        };
        let formula = read(written, self.sheets, cell.sheet)?;
        let mut expression = String::new();
        for piece in &formula.pieces {
            match piece {
                Piece::Text(text) => expression.push_str(text),
                Piece::One(read) => {
                    self.needed(*read)?;
                    expression.push_str(&format!("{}.clone()", name(*read)));
                }
                Piece::Many(cells) => {
                    let mut items = Vec::new();
                    for &read in cells {
                        let raw = self.raw(read);
                        if number(raw).is_some() || formula_in(raw).is_some() {
                            self.needed(read)?;
                            items.push(format!("a64::from({}.clone())", name(read)));
                        }
                    }
                    expression.push_str(&format!("&[{}]", items.join(", ")));
                }
            }
        }
        self.called.extend(formula.called);
        self.body.push((format!("let {} = {expression}", name(cell)), cell));
        self.body.push((format!("{SIGIL} {}", name(cell)), cell));
        Ok(())
    }

    fn needed(&mut self, cell: Cell) -> Result<(), String> {
        let address = display_addr(cell.col, cell.row);
        if self.raw(cell).is_empty() {
            return Err(format!("{address} is empty"));
        }
        self.wrote(cell).map_err(|why| match why.as_str() {
            "cycle" => why,
            _ => format!("{address} has an error"),
        })
    }
}

fn defines(note: &str, function: &str) -> bool {
    note.lines().any(|line| {
        let line = line.trim_start();
        let line = line.strip_prefix("pub ").unwrap_or(line);
        line.strip_prefix("fn ").is_some_and(|rest| word(rest.trim_start()) == function)
    })
}

/// the Cordial program that shows every formula in the wanted sheets, one line each
pub fn program(note: &str, sheets: &[Sheet], wanted: &[usize], left_out: &BTreeMap<Cell, String>) -> Program {
    let mut writer =
        Writer { sheets, left_out, done: BTreeMap::new(), open: Vec::new(), body: Vec::new(), called: BTreeSet::new() };
    let mut refused = Vec::new();
    for &sheet in wanted {
        for cell in covered(sheets, sheet, (0, 0), (u32::MAX, u32::MAX)) {
            if formula_in(writer.raw(cell)).is_none() {
                continue;
            }
            if let Err(why) = writer.wrote(cell) {
                refused.push((cell, why));
            }
        }
    }
    let (totals, others): (Vec<_>, Vec<_>) = writer
        .called
        .iter()
        .partition(|called| TOTALS.iter().any(|(name, _)| name == called) && !defines(note, called));
    let note = if others.is_empty() { "" } else { note };
    let totals: String = TOTALS.iter().filter(|(name, _)| totals.iter().any(|called| called == name)).map(|(_, code)| *code).collect();
    let mut code = format!("mod note {{\n{note}\npub mod cells {{\nenable dynamic\nuse super::*\n{totals}pub fn show() {{\n");
    let first = code.lines().count() + 1;
    let lines = writer.body.iter().enumerate().map(|(at, (_, cell))| (first + at, *cell)).collect();
    for (line, _) in &writer.body {
        code.push_str(line);
        code.push('\n');
    }
    code.push_str("}\n}\n}\nfn main() {\nnote::cells::show()\n}\n");
    Program { code, lines, refused }
}

/// the lines written for one table's formulas, then what each refused cell says
pub fn written(rows: &[&[&str]]) -> Vec<String> {
    let rows = rows.iter().map(|row| row.iter().map(|cell| cell.to_string()).collect()).collect();
    let sheet = Sheet { names: vec!["budget".to_string()], rows };
    let program = program("", &[sheet], &[0], &BTreeMap::new());
    let lines: Vec<&str> = program.code.lines().collect();
    let shown = program.lines.iter().map(|(line, _)| lines[line - 1].to_string());
    shown.chain(program.refused.iter().map(|(cell, why)| format!("{}: {why}", display_addr(cell.col, cell.row)))).collect()
}
