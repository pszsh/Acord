use crate::interp::ast::{CellRefTarget, Expr, Stmt};
use crate::interp::parse::Parser;
use crate::interp::tables::parse_cell_address;
use crate::interp::token::{tokenize, Lexicon};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FormulaRef {
    pub block: Option<String>,
    pub table: String,
    pub from: (u32, u32),
    pub to: (u32, u32),
}

impl FormulaRef {
    fn cell(block: Option<String>, table: String, cell: (u32, u32)) -> FormulaRef {
        FormulaRef { block, table, from: cell, to: cell }
    }

    pub fn covers(&self, (c, r): (u32, u32)) -> bool {
        (self.from.0..=self.to.0).contains(&c) && (self.from.1..=self.to.1).contains(&r)
    }
}

pub struct ParsedFormula {
    pub(crate) ast: Expr,
}

pub fn parse_formula(text: &str) -> Result<ParsedFormula, String> {
    parse_formula_with(text, Lexicon::default())
}

pub fn parse_formula_with(text: &str, lex: Lexicon) -> Result<ParsedFormula, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("empty formula".into());
    }
    let tokens = tokenize(trimmed, lex).map_err(|d| d.to_string())?;
    let mut parser = Parser::new(tokens);
    let ast = parser.parse_expr().map_err(|d| d.to_string())?;
    Ok(ParsedFormula { ast })
}

impl ParsedFormula {
    pub fn refs(&self, current_table: &str) -> Vec<FormulaRef> {
        let mut out = Vec::new();
        collect_formula_refs(&self.ast, current_table, &mut out);
        out
    }
}

fn collect_formula_refs(expr: &Expr, current_table: &str, out: &mut Vec<FormulaRef>) {
    match expr {
        Expr::CellRef { block, table, target } => {
            let tname = match table {
                Some(t) => t.clone(),
                None => current_table.to_string(),
            };
            match target {
                CellRefTarget::Cell(c, r) => out.push(FormulaRef::cell(block.clone(), tname, (*c, *r))),
                CellRefTarget::Range(c0, r0, c1, r1) => out.push(FormulaRef {
                    block: block.clone(),
                    table: tname,
                    from: (*c0.min(c1), *r0.min(r1)),
                    to: (*c0.max(c1), *r0.max(r1)),
                }),
                CellRefTarget::Whole => out.push(FormulaRef { block: block.clone(), table: tname, from: (0, 0), to: (u32::MAX, u32::MAX) }),
            }
        }
        Expr::Ident(name) => {
            if !current_table.is_empty() && let Some((c, r)) = parse_cell_address(name) {
                out.push(FormulaRef::cell(None, current_table.to_string(), (c, r)));
            }
        }
        Expr::BinOp(_, l, r) => {
            collect_formula_refs(l, current_table, out);
            collect_formula_refs(r, current_table, out);
        }
        Expr::UnaryOp(_, inner) => collect_formula_refs(inner, current_table, out),
        Expr::Call(_, args) => {
            for a in args {
                collect_formula_refs(a, current_table, out);
            }
        }
        Expr::Array(items) => {
            for i in items {
                collect_formula_refs(i, current_table, out);
            }
        }
        Expr::Index(target, idx) => {
            collect_formula_refs(target, current_table, out);
            collect_formula_refs(idx, current_table, out);
        }
        Expr::Range(s, e) => {
            collect_formula_refs(s, current_table, out);
            collect_formula_refs(e, current_table, out);
        }
        Expr::IsCheck(inner, _) => collect_formula_refs(inner, current_table, out),
        Expr::Field(inner, _) => collect_formula_refs(inner, current_table, out),
        Expr::Struct(fields) => {
            for (_, expr) in fields {
                collect_formula_refs(expr, current_table, out);
            }
        }
        Expr::MethodCall(recv, _, args) => {
            collect_formula_refs(recv, current_table, out);
            for a in args {
                collect_formula_refs(a, current_table, out);
            }
        }
        Expr::StaticCall(_, _, args) => {
            for a in args {
                collect_formula_refs(a, current_table, out);
            }
        }
        Expr::Path { args, .. } => {
            if let Some(a) = args {
                for e in a {
                    collect_formula_refs(e, current_table, out);
                }
            }
        }
        Expr::ComplexPair(l, r) => {
            collect_formula_refs(l, current_table, out);
            collect_formula_refs(r, current_table, out);
        }
        Expr::Lambda(def) => {
            for st in &def.body {
                collect_stmt_formula_refs(st, current_table, out);
            }
        }
        Expr::If(cond, then_body, else_body) => {
            collect_formula_refs(cond, current_table, out);
            for st in then_body.iter().chain(else_body) {
                collect_stmt_formula_refs(st, current_table, out);
            }
        }
        Expr::Qualified(_, _)
        | Expr::Num(_) | Expr::BigInt(_) | Expr::Rational(_) | Expr::Spice(_, _)
        | Expr::Str(_) | Expr::Bool(_) | Expr::SolveMacro { .. } => {}
    }
}

fn collect_stmt_formula_refs(stmt: &Stmt, current_table: &str, out: &mut Vec<FormulaRef>) {
    let walk_block = |stmts: &[Stmt], out: &mut Vec<FormulaRef>| {
        for st in stmts {
            collect_stmt_formula_refs(st, current_table, out);
        }
    };
    match stmt {
        Stmt::Let(_, _, e) | Stmt::Const(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
            collect_formula_refs(e, current_table, out);
        }
        Stmt::PathAssign(target, e) => {
            collect_formula_refs(target, current_table, out);
            collect_formula_refs(e, current_table, out);
        }
        Stmt::While(cond, body) => {
            collect_formula_refs(cond, current_table, out);
            walk_block(body, out);
        }
        Stmt::IfElse(cond, then_body, else_body) => {
            collect_formula_refs(cond, current_table, out);
            walk_block(then_body, out);
            if let Some(b) = else_body {
                walk_block(b, out);
            }
        }
        Stmt::ForLoop(_, iterable, body) => {
            collect_formula_refs(iterable, current_table, out);
            walk_block(body, out);
        }
        Stmt::FnDef { body, .. } => walk_block(body, out),
        Stmt::CellAssign { value, .. } => collect_formula_refs(value, current_table, out),
        Stmt::ImplBlock { methods, .. } => walk_block(methods, out),
        Stmt::Use(_, _, _)
        | Stmt::Enable(..)
        | Stmt::SolveDef { .. }
        | Stmt::TraitDef { .. }
        | Stmt::StructDef { .. }
        | Stmt::EnumDef { .. } => {}
    }
}
