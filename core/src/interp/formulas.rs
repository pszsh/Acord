use crate::interp::ast::{CellRefTarget, Expr};
use crate::interp::parse::Parser;
use crate::interp::tables::parse_cell_address;
use crate::interp::token::tokenize;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FormulaRef {
    pub block: Option<String>,
    pub table: String,
    pub cell: (u32, u32),
}

pub struct ParsedFormula {
    pub(crate) ast: Expr,
}

pub fn parse_formula(text: &str) -> Result<ParsedFormula, String> {
    parse_formula_with(text, false, false)
}

pub fn parse_formula_with(text: &str, spice: bool, exact: bool) -> Result<ParsedFormula, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("empty formula".into());
    }
    let tokens = tokenize(trimmed, spice, exact).map_err(|d| d.to_string())?;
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
                CellRefTarget::Cell(c, r) => {
                    out.push(FormulaRef { block: block.clone(), table: tname, cell: (*c, *r) });
                }
                CellRefTarget::Range(c0, r0, c1, r1) => {
                    let (cmin, cmax) = if c0 <= c1 { (*c0, *c1) } else { (*c1, *c0) };
                    let (rmin, rmax) = if r0 <= r1 { (*r0, *r1) } else { (*r1, *r0) };
                    for r in rmin..=rmax {
                        for c in cmin..=cmax {
                            out.push(FormulaRef {
                                block: block.clone(),
                                table: tname.clone(),
                                cell: (c, r),
                            });
                        }
                    }
                }
                CellRefTarget::Whole => {
                    out.push(FormulaRef { block: block.clone(), table: tname, cell: (0, 0) });
                }
            }
        }
        Expr::Ident(name) => {
            if !current_table.is_empty() {
                if let Some((c, r)) = parse_cell_address(name) {
                    out.push(FormulaRef {
                        block: None,
                        table: current_table.to_string(),
                        cell: (c, r),
                    });
                }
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
        Expr::Qualified(_, _)
        | Expr::Num(_) | Expr::BigInt(_) | Expr::Rational(_) | Expr::Spice(_, _)
        | Expr::Str(_) | Expr::Bool(_) | Expr::SolveMacro { .. } => {}
    }
}
