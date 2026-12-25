use std::collections::{BTreeMap, HashMap};

use acord_compiler::{Level, Outcome, Run};
use acord_core::formula::{self, Cell, Program, Sheet, SIGIL};

use super::types::ERROR_PREFIX;
use crate::module::{compute_positional_ids, detect_table_names, normalize_name, Module, TableNameScope};
use crate::selection::BlockId;
use crate::table_block::TableBlock;

/// the formulas of one section, and what each one that cannot run says
#[derive(Default)]
pub(super) struct Refused {
    written: String,
    cells: BTreeMap<Cell, String>,
}

struct Tables {
    ids: Vec<BlockId>,
    sheets: Vec<Sheet>,
}

impl super::EditorState {
    fn table_at(&self, id: BlockId) -> Option<&TableBlock> {
        self.registry.get(&id)?.as_any().downcast_ref::<TableBlock>().filter(|table| !table.is_eval_result)
    }

    /// every table in the document, under the names the module can call it by
    fn tables_seen_from(&self, module: &Module) -> Tables {
        let infos = self.build_block_infos();
        let headings = detect_table_names(&infos);
        let owner = |id: BlockId| self.modules.iter().find(|m| m.block_ids.contains(&id)).map(|m| m.name.as_str());
        let mut tables = Tables { ids: Vec::new(), sheets: Vec::new() };
        for (id, position, _) in &compute_positional_ids(&infos).tables {
            let Some(table) = self.table_at(*id) else { continue };
            let position = position.to_lowercase();
            let mut names = vec![position.clone()];
            names.extend(owner(*id).map(|owner| format!("{owner}::{position}")));
            if let Some(heading) = headings.iter().find(|heading| heading.table_id == *id) {
                let name = normalize_name(&heading.name);
                names.extend(owner(*id).map(|owner| format!("{owner}::{name}")));
                if heading.scope == TableNameScope::Global || module.block_ids.contains(id) {
                    names.push(name);
                }
            }
            tables.ids.push(*id);
            tables.sheets.push(Sheet { names, rows: table.rows.clone() });
        }
        tables
    }

    pub(super) fn has_formulas(&self, module: &Module) -> bool {
        module
            .block_ids
            .iter()
            .filter_map(|&id| self.table_at(id))
            .any(|table| table.rows.iter().flatten().any(|cell| cell.trim_start().starts_with(SIGIL)))
    }

    /// shows each formula of the module's tables, leaving out the ones the compiler refuses until the rest run
    pub(super) fn place_formulas(&mut self, module: &Module, code: &str, neighbours: &super::neighbours::Neighbours) {
        let (code, beside) = (neighbours.within(code), neighbours.beside_module());
        let code = code.as_str();
        let tables = self.tables_seen_from(module);
        let wanted: Vec<usize> = (0..tables.ids.len()).filter(|&at| module.block_ids.contains(&tables.ids[at])).collect();
        let mut refused = self.refused_formulas.remove(&module.name).unwrap_or_default();
        let written = |left_out: &BTreeMap<Cell, String>| {
            let mut program = formula::program(code, &tables.sheets, &wanted, left_out);
            if program.code.contains(code) {
                program.code.push_str(&beside);
            }
            program
        };
        let whole = written(&BTreeMap::new());
        if refused.written != whole.code {
            refused = Refused { written: whole.code, cells: BTreeMap::new() };
        }
        let shown = loop {
            let program = written(&refused.cells);
            if program.lines.is_empty() {
                break Some((program, HashMap::new()));
            }
            let Some(compiled) = self.compiled.as_mut() else { break None };
            let Some(outcome) = compiled.outcome(&format!("{}/tables", module.name), &program.code, self.baseline).cloned() else {
                break None;
            };
            if !compiled.settled(&format!("{}/tables", module.name)) {
                break None;
            }
            match ran(&program, outcome) {
                Ok(values) => break Some((program, values)),
                Err(errors) => refused.cells.extend(errors),
            }
        };
        if let Some((program, values)) = shown {
            self.computed_cells.retain(|(id, _, _), _| !module.block_ids.contains(id));
            let errors = program.refused.into_iter().map(|(cell, why)| (cell, format!("{ERROR_PREFIX}{why}")));
            for (cell, text) in values.into_iter().chain(errors) {
                self.computed_cells.insert((tables.ids[cell.sheet], cell.col, cell.row), text);
            }
        }
        self.refused_formulas.insert(module.name.clone(), refused);
    }
}

/// what each cell shows, or why cells have to be left out
fn ran(program: &Program, outcome: Outcome) -> Result<HashMap<Cell, String>, BTreeMap<Cell, String>> {
    let on_line = |line: usize| program.lines.iter().find(|(at, _)| *at == line).map(|(_, cell)| *cell);
    let everywhere = |why: String| program.lines.iter().map(|(_, cell)| (*cell, why.clone())).collect();
    match outcome {
        Outcome::Unavailable(why) => Err(everywhere(why)),
        Outcome::Refused(diagnostics) => {
            let errors: Vec<_> = diagnostics.iter().filter(|d| d.level == Level::Error).collect();
            let placed: BTreeMap<Cell, String> =
                errors.iter().rev().filter_map(|d| Some((on_line(d.line)?, d.message.clone()))).collect();
            match placed.is_empty() {
                true => Err(everywhere(errors.first().map_or("the code did not compile".to_string(), |d| d.message.clone()))),
                false => Err(placed),
            }
        }
        Outcome::Ran(Run { shown, panicked, .. }) => {
            if let Some(panicked) = panicked {
                return Err(match panicked.line.and_then(on_line) {
                    Some(cell) => BTreeMap::from([(cell, panicked.message)]),
                    None => everywhere(panicked.message),
                });
            }
            Ok(shown.into_iter().filter_map(|value| Some((on_line(value.line)?, value.text))).collect())
        }
    }
}

/// what a document's formula cells show once its tables are compiled and run, by address
pub fn cells_shown(document: &str) -> Result<Vec<String>, String> {
    let editor = super::compiled::settled(document)?;
    let mut cells: Vec<(usize, u32, u32, &String)> = editor
        .computed_cells
        .iter()
        .map(|((id, col, row), text)| (editor.layout.iter().position(|at| at == id).unwrap_or(0), *row, *col, text))
        .collect();
    cells.sort();
    Ok(cells.into_iter().map(|(_, row, col, text)| format!("{} {text}", acord_core::cells::display_addr(col, row))).collect())
}
