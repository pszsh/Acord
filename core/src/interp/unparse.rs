use crate::interp::ast::{CellRefTarget, Doc, Expr, LambdaDef, Op, Stmt};
use crate::interp::docs::member_list;
use crate::interp::value::{FnRef, Value};
use crate::interp::{FnDef, Interpreter};

pub(crate) fn expr(e: &Expr) -> Result<String, String> {
    emit(e, 0)
}

thread_local! {
    static RUST_LINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn stmt(s: &Stmt, indent: usize) -> Result<String, String> {
    let rust = line_exprs(s).into_iter().any(holds_rust_not);
    let outer = RUST_LINE.replace(rust);
    let written = stmt_text(s, indent);
    RUST_LINE.set(outer);
    written.map(|text| if rust { text + ";" } else { text })
}

fn line_exprs(s: &Stmt) -> Vec<&Expr> {
    match s {
        Stmt::Let(_, _, e) | Stmt::Const(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => vec![e],
        Stmt::PathAssign(lhs, e) => vec![lhs, e],
        Stmt::While(c, _) | Stmt::IfElse(c, _, _) | Stmt::ForLoop(_, c, _) => vec![c],
        Stmt::CellAssign { value, .. } => vec![value],
        _ => Vec::new(),
    }
}

fn holds_rust_not(e: &Expr) -> bool {
    match e {
        Expr::UnaryOp(Op::BitNot, _) => true,
        Expr::Lambda(def) => matches!(def.body.as_slice(), [Stmt::Return(body)] if holds_rust_not(body)),
        Expr::If(c, then_body, else_body) => {
            holds_rust_not(c) || then_body.iter().chain(else_body).flat_map(line_exprs).any(holds_rust_not)
        }
        Expr::ComplexPair(a, b) | Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) => holds_rust_not(a) || holds_rust_not(b),
        Expr::UnaryOp(_, a) | Expr::IsCheck(a, _) | Expr::Field(a, _) => holds_rust_not(a),
        Expr::Call(_, items) | Expr::Array(items) | Expr::StaticCall(_, _, items) => items.iter().any(holds_rust_not),
        Expr::MethodCall(receiver, _, items) => holds_rust_not(receiver) || items.iter().any(holds_rust_not),
        Expr::Struct(fields) => fields.iter().any(|(_, v)| holds_rust_not(v)),
        Expr::Path { args, .. } => args.iter().flatten().any(holds_rust_not),
        Expr::Num(_) | Expr::BigInt(_) | Expr::Rational(_) | Expr::Spice(_, _) | Expr::Str(_) | Expr::Bool(_)
        | Expr::Ident(_) | Expr::CellRef { .. } | Expr::SolveMacro { .. } | Expr::Qualified(_, _) => false,
    }
}

fn stmt_text(s: &Stmt, indent: usize) -> Result<String, String> {
    let pad = "    ".repeat(indent);
    let out = match s {
        Stmt::Let(name, ann, e) => format!("{}let {}{} = {}", pad, name, annotation(ann), expr(e)?),
        Stmt::Const(name, ann, e) => format!("{}const {}{} = {}", pad, name, annotation(ann), expr(e)?),
        Stmt::Assign(name, e) => format!("{}{} = {}", pad, name, expr(e)?),
        Stmt::PathAssign(lhs, e) => format!("{}{} = {}", pad, expr(lhs)?, expr(e)?),
        Stmt::Return(e) => format!("{}return {}", pad, expr(e)?),
        Stmt::ExprStmt(e) => format!("{}{}", pad, expr(e)?),
        Stmt::Use(segs, wild, alias) => {
            let mut s = format!("{}use {}", pad, segs.join("::"));
            if *wild {
                s.push_str("::*");
            }
            if let Some(name) = alias {
                s.push_str(&format!(" as {}", name));
            }
            s
        }
        Stmt::Enable(name, on) => format!("{}{} {}", pad, if *on { "enable" } else { "disable" }, name),
        Stmt::While(c, body) => {
            format!("{}while {} {{\n{}\n{}}}", pad, expr(c)?, block(body, indent + 1)?, pad)
        }
        Stmt::IfElse(c, then_body, else_body) => {
            let mut s = format!("{}if {} {{\n{}\n{}}}", pad, expr(c)?, block(then_body, indent + 1)?, pad);
            if let Some(els) = else_body {
                s.push_str(&format!(" else {{\n{}\n{}}}", block(els, indent + 1)?, pad));
            }
            s
        }
        Stmt::ForLoop(v, it, body) => {
            format!("{}for {} in {} {{\n{}\n{}}}", pad, v, expr(it)?, block(body, indent + 1)?, pad)
        }
        Stmt::FnDef { name, params, return_type, body, doc, public } => {
            let f = FnDef::new(params.clone(), return_type.clone(), body.clone());
            reindent(&fn_def(name, &f, doc, *public)?, indent)
        }
        Stmt::CellAssign { block, table, cell, value } => {
            format!("{}@{}:{} = {}", pad, table_ref(block.as_deref(), table), addr(cell.0, cell.1), expr(value)?)
        }
        Stmt::SolveDef { name, params, target_var, source_fn, source_args, result_var } => {
            format!(
                "{}let {}({}) = {} where {}({}) = {}",
                pad, name, params.join(", "), target_var, source_fn, source_args.join(", "), result_var
            )
        }
        Stmt::TraitDef { name, methods, doc, public } => {
            let method_pad = format!("{pad}    ");
            let inner = methods.iter()
                .map(|m| format!("{}{}fn {}()", doc_lines(doc.member(m), &method_pad), method_pad, m))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "{}{}{}trait {} {{\n{}\n{}}}",
                doc_lines(doc.text.as_deref(), &pad),
                pad,
                visibility(*public),
                name,
                inner,
                pad
            )
        }
        Stmt::ImplBlock { type_name, trait_name, methods } => {
            let head = match trait_name {
                Some(t) => format!("impl {} for {}", t, type_name),
                None => format!("impl {}", type_name),
            };
            let inner = block(methods, indent + 1)?;
            format!("{}{} {{\n{}\n{}}}", pad, head, inner, pad)
        }
        Stmt::StructDef { name, fields, doc, public } => {
            let inner = fields.iter()
                .map(|field| format!("{}    {},", pad, member_list(std::slice::from_ref(field), Some(doc))))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "{}{}{}Struct {} {{\n{}\n{}}}",
                doc_lines(doc.text.as_deref(), &pad),
                pad,
                visibility(*public),
                name,
                inner,
                pad
            )
        }
    };
    Ok(out)
}

fn annotation(ann: &Option<String>) -> String {
    match ann {
        Some(t) => format!(": {}", t),
        None => String::new(),
    }
}

fn doc_lines(doc: Option<&str>, pad: &str) -> String {
    doc.map(|text| {
        text.lines()
            .map(|line| match line.is_empty() {
                true => format!("{pad}///\n"),
                false => format!("{pad}/// {line}\n"),
            })
            .collect()
    })
    .unwrap_or_default()
}

pub(crate) fn visibility(public: bool) -> &'static str {
    match public {
        true => "pub ",
        false => "",
    }
}

pub(crate) fn fn_def(name: &str, f: &FnDef, doc: &Doc, public: bool) -> Result<String, String> {
    let params = member_list(&f.params, Some(doc));
    let ret = match &f.return_type {
        Some(t) => format!(" -> {}", t),
        None => String::new(),
    };
    let body = match f.body.as_slice() {
        [Stmt::Return(e)] | [Stmt::ExprStmt(e)] => format!("    return {}", expr(e)?),
        stmts => block(stmts, 1)?,
    };
    let mut body: Vec<String> = body.lines().map(|line| with_local_doc(line, doc)).collect();
    let tail_returns = matches!(f.body.last(), Some(Stmt::Return(_) | Stmt::ExprStmt(_)));
    let return_line = match tail_returns {
        true => body.len().checked_sub(1),
        false => body.iter().position(|line| line.trim_start().starts_with("return ")),
    };
    if let (Some(text), Some(at)) = (&doc.returns, return_line) {
        body[at] = format!("{} \\\\ {text} \\\\", body[at]);
    }
    Ok(format!(
        "{}{}fn {}({}){} {{\n{}\n}}",
        doc_lines(doc.text.as_deref(), ""),
        visibility(public),
        name,
        params,
        ret,
        body.join("\n")
    ))
}

fn with_local_doc(line: &str, doc: &Doc) -> String {
    let code = line.trim_start();
    let bound = code
        .strip_prefix("let ")
        .or_else(|| code.strip_prefix("const "))
        .map(|rest| rest.split([' ', ':', '=']).next().unwrap_or(""));
    match bound.and_then(|name| doc.local(name)) {
        Some(text) => format!("{line} \\\\ {text} \\\\"),
        None => line.to_string(),
    }
}

pub(crate) fn value_source(v: &Value) -> Result<String, String> {
    match v {
        Value::Number(n) => fmt_num(*n),
        Value::Fn(f) => match f.as_ref() {
            FnRef::Named(n) => Ok(n.clone()),
            FnRef::Lambda { def, .. } => lambda_source(def),
        },
        Value::Big(crate::interp::value::Num::Complex(re, im)) => {
            Ok(format!("{};;{}", value_source(re)?, value_source(im)?))
        }
        Value::Big(n) => Ok(n.display()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Str(s) => Ok(escape_str(s)),
        Value::Array(items) => {
            let parts: Result<Vec<String>, String> = items.iter().map(value_source).collect();
            Ok(format!("[{}]", parts?.join(", ")))
        }
        Value::Struct(s) => {
            let map = s;
            let mut parts = Vec::new();
            for (k, val) in map.iter() {
                if k == crate::interp::value::TYPE_TAG {
                    continue;
                }
                parts.push(format!("{}: {}", struct_key(k), value_source(val)?));
            }
            Ok(format!("{{{}}}", parts.join(", ")))
        }
        Value::Spice(n, unit) => match n {
            crate::interp::value::Mag::Float(f) => spice_literal(*f, unit),
            crate::interp::value::Mag::Exact(crate::interp::value::Num::Int(i)) => {
                Ok(format!("{}{}", i, unit))
            }
            crate::interp::value::Mag::Exact(e) => Err(format!(
                "{} {} has no unit literal form",
                e.display(),
                unit
            )),
        },
        Value::Void => Err("void has no source form".into()),
        Value::Ring(_) => Err("ring has no source form".into()),
        Value::Extern(_) => Err("extern handle has no source form".into()),
        Value::Error(e) => Err(format!("cannot spit an error value: {}", e)),
    }
}

pub(crate) fn needs_spice_guard(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.windows(2).any(|w| w[0].is_ascii_digit() && w[1].is_ascii_uppercase())
}

impl Interpreter {
    pub(crate) fn spit_source(&mut self, arg: &Expr, depth: u32) -> Result<String, String> {
        if let Expr::Ident(name) = arg {
            if let Some(fdef) = self.fns.get(name).cloned() {
                let doc = self.docs.get(name).cloned().unwrap_or_default();
                return Ok(guarded(fn_def(name, &fdef, &doc, self.public.contains(name))?));
            }
            if self.solved_fns.contains_key(name) {
                return self.spit_solved(name);
            }
        }
        let v = self.eval_expr(arg, depth)?;
        Ok(guarded(value_source(&v)?))
    }

    fn spit_solved(&self, name: &str) -> Result<String, String> {
        let form = self.solved_form(name)?;
        let source = self.solved_source(name, &form)?;
        Ok(match form.rearranged {
            Some(_) => guarded(source),
            None => source,
        })
    }

    pub(crate) fn solved_form(&self, name: &str) -> Result<SolvedForm, String> {
        let def = self.solved_fns.get(name)
            .ok_or_else(|| format!("undefined solved function '{}'", name))?;
        let fdef = self.fns.get(&def.source_fn)
            .ok_or_else(|| format!("solve source function '{}' is no longer defined", def.source_fn))?;
        let solve_var = fdef.params.get(def.solve_param_idx)
            .map(|(p, _)| p.clone())
            .ok_or_else(|| format!("solve parameter index out of range for '{}'", def.source_fn))?;
        let result_sym = if def.new_params.first().map(|s| s.as_str()) == Some("target") {
            def.source_fn.clone()
        } else {
            def.new_params.first().cloned().unwrap_or_else(|| def.source_fn.clone())
        };
        let rearranged = match fdef.body.as_slice() {
            [Stmt::Return(e)] | [Stmt::ExprStmt(e)] => crate::interp::cas::solve_expr(e, &solve_var, &result_sym).ok(),
            _ => None,
        };
        let mut params = vec![result_sym];
        params.extend(def.new_params.iter().skip(1).cloned());
        Ok(SolvedForm { params, rearranged, solve_var, source_fn: def.source_fn.clone(), return_type: fdef.return_type.clone() })
    }

    pub(crate) fn solved_source(&self, name: &str, form: &SolvedForm) -> Result<String, String> {
        match &form.rearranged {
            Some(body) => {
                let params = form.params.iter().map(|p| (p.clone(), None)).collect();
                let solved = FnDef::new(params, form.return_type.clone(), vec![Stmt::Return(body.clone())]);
                fn_def(name, &solved, &Doc::default(), false)
            }
            None => Ok(format!("let {} = solve!({}, {})", name, form.solve_var, form.source_fn)),
        }
    }
}

pub(crate) struct SolvedForm {
    pub params: Vec<String>,
    pub rearranged: Option<Expr>,
    pub solve_var: String,
    pub source_fn: String,
    return_type: Option<String>,
}

fn guarded(src: String) -> String {
    if needs_spice_guard(&src) {
        format!("enable spice\n{}", src)
    } else {
        src
    }
}

fn lambda_source(def: &LambdaDef) -> Result<String, String> {
    let head = format!("|{}|", def.params.join(", "));
    match def.body.as_slice() {
        [Stmt::Return(e)] if !holds_rust_not(e) => Ok(format!("{} {}", head, emit(e, 1)?)),
        stmts => Ok(format!("{} {{\n{}\n}}", head, block(stmts, 1)?)),
    }
}

fn block(stmts: &[Stmt], indent: usize) -> Result<String, String> {
    let mut lines = Vec::with_capacity(stmts.len());
    for s in stmts {
        lines.push(stmt(s, indent)?);
    }
    Ok(lines.join("\n"))
}

fn reindent(s: &str, indent: usize) -> String {
    let pad = "    ".repeat(indent);
    s.lines()
        .map(|l| if l.is_empty() { String::new() } else { format!("{}{}", pad, l) })
        .collect::<Vec<_>>()
        .join("\n")
}

fn emit(e: &Expr, min_prec: u8) -> Result<String, String> {
    let s = emit_inner(e)?;
    if prec(e) < min_prec {
        Ok(format!("({})", s))
    } else {
        Ok(s)
    }
}

fn emit_inner(e: &Expr) -> Result<String, String> {
    match e {
        Expr::Num(n) => fmt_num(*n),
        Expr::Lambda(def) => lambda_source(def),
        Expr::If(c, then_body, else_body) => if_source(c, then_body, else_body),
        Expr::ComplexPair(l, r) => Ok(format!("{} ;; {}", emit(l, 1)?, emit(r, 1)?)),
        Expr::BigInt(i) => Ok(i.to_string()),
        Expr::Rational(r) => Ok(r.to_string()),
        Expr::Spice(n, unit) => spice_literal(*n, unit),
        Expr::Str(s) => Ok(escape_str(s)),
        Expr::Bool(b) => Ok(b.to_string()),
        Expr::Ident(name) => Ok(name.clone()),
        Expr::BinOp(op, l, r) => {
            let p = op_level(*op);
            let right_assoc = matches!(op, Op::Pow);
            let (lp, rp) = if right_assoc { (p + 1, p) } else { (p, p + 1) };
            Ok(format!("{} {} {}", emit(l, lp)?, op_glyph(*op), emit(r, rp)?))
        }
        Expr::UnaryOp(Op::BitNot, _) if !RUST_LINE.get() => {
            Err("Rust's `!` can only be written back inside a statement".to_string())
        }
        Expr::UnaryOp(Op::Not, x) if RUST_LINE.get() => Ok(format!("not {}", emit(x, UNARY)?)),
        Expr::UnaryOp(op, x) => Ok(format!("{}{}", op_glyph(*op), emit(x, UNARY)?)),
        Expr::Call(name, args) => Ok(format!("{}({})", name, emit_args(args)?)),
        Expr::Array(items) => Ok(format!("[{}]", emit_args(items)?)),
        Expr::Index(base, idx) => Ok(format!("{}[{}]", emit(base, ATOM)?, emit(idx, 0)?)),
        Expr::Range(s, e) => Ok(format!("{}..{}", emit(s, 1)?, emit(e, 1)?)),
        Expr::IsCheck(x, ty) => Ok(format!("{} is {}", emit(x, 4)?, ty)),
        Expr::CellRef { block, table, target } => Ok(cell_ref(block.as_deref(), table.as_deref(), target)),
        Expr::SolveMacro { var, source_fn } => Ok(format!("solve!({}, {})", var, source_fn)),
        Expr::Struct(fields) => {
            let mut parts = Vec::with_capacity(fields.len());
            for (k, v) in fields {
                parts.push(format!("{}: {}", struct_key(k), emit(v, 0)?));
            }
            Ok(format!("{{{}}}", parts.join(", ")))
        }
        Expr::Field(base, name) => Ok(format!("{}.{}", emit(base, ATOM)?, name)),
        Expr::MethodCall(recv, method, args) => {
            Ok(format!("{}.{}({})", emit(recv, ATOM)?, method, emit_args(args)?))
        }
        Expr::StaticCall(ty, method, args) => {
            Ok(format!("{}::{}({})", ty, method, emit_args(args)?))
        }
        Expr::Qualified(base, seg) => Ok(format!("{}::{}", base, seg)),
        Expr::Path { segments, type_args, args } => {
            let mut base = segments.join("::");
            if !type_args.is_empty() {
                base.push_str(&format!("::<{}>", type_args.join(", ")));
            }
            match args {
                Some(a) => Ok(format!("{}({})", base, emit_args(a)?)),
                None => Ok(base),
            }
        }
    }
}

fn if_source(cond: &Expr, then_body: &[Stmt], else_body: &[Stmt]) -> Result<String, String> {
    let otherwise = match else_body {
        [Stmt::ExprStmt(Expr::If(c, t, e))] => if_source(c, t, e)?,
        _ => branch_source(else_body)?,
    };
    Ok(format!("if {} {} else {}", emit(cond, 0)?, branch_source(then_body)?, otherwise))
}

fn branch_source(body: &[Stmt]) -> Result<String, String> {
    if let [only] = body {
        let line = stmt(only, 0)?;
        if !line.contains('\n') {
            return Ok(format!("{{ {line} }}"));
        }
    }
    Ok(format!("{{\n{}\n}}", block(body, 1)?))
}

fn emit_args(args: &[Expr]) -> Result<String, String> {
    let parts: Result<Vec<String>, String> = args.iter().map(|a| emit(a, 0)).collect();
    Ok(parts?.join(", "))
}

fn prec(e: &Expr) -> u8 {
    match e {
        Expr::Range(_, _) => 0,
        Expr::ComplexPair(_, _) => 0,
        Expr::BinOp(op, _, _) => op_level(*op),
        Expr::UnaryOp(_, _) => UNARY,
        Expr::IsCheck(_, _) => 3,
        _ => ATOM,
    }
}

const UNARY: u8 = 11;
const ATOM: u8 = 12;

fn op_level(op: Op) -> u8 {
    match op {
        Op::Or => 1,
        Op::And => 2,
        Op::Eq | Op::Neq | Op::Lt | Op::Gt | Op::Lte | Op::Gte => 3,
        Op::BitOr => 4,
        Op::Xor => 5,
        Op::BitAnd => 6,
        Op::Shl | Op::Shr => 7,
        Op::Add | Op::Sub => 8,
        Op::Mul | Op::Div | Op::Mod => 9,
        Op::Pow => 10,
        Op::Not | Op::Neg | Op::Strip | Op::BitNot => UNARY,
    }
}

pub(crate) fn op_glyph(op: Op) -> &'static str {
    match op {
        Op::Add => "+",
        Op::Sub => "-",
        Op::Mul => "*",
        Op::Div => "/",
        Op::Mod => "%",
        Op::Pow => "^",
        Op::Eq => "==",
        Op::Neq => "!=",
        Op::Lt => "<",
        Op::Gt => ">",
        Op::Lte => "<=",
        Op::Gte => ">=",
        Op::And => "&&",
        Op::Or => "||",
        Op::Not => "!",
        Op::Neg => "-",
        Op::Strip => "~",
        Op::BitAnd => "&",
        Op::BitOr => "|",
        Op::Xor => "xor",
        Op::Shl => "<<",
        Op::Shr => ">>",
        Op::BitNot => "!",
    }
}

fn fmt_num(n: f64) -> Result<String, String> {
    if !n.is_finite() {
        return Err(format!("cannot render non-finite number {}", n));
    }
    Ok(format!("{}", n))
}

fn spice_literal(n: f64, unit: &str) -> Result<String, String> {
    if unit.is_empty() {
        return fmt_num(n);
    }
    if unit.chars().all(|c| c.is_ascii_alphabetic()) {
        Ok(format!("{}{}", fmt_num(n)?, unit))
    } else {
        Err(format!("cannot render spice value with derived unit '{}'", unit))
    }
}

fn escape_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn struct_key(k: &str) -> String {
    if is_ident(k) {
        k.to_string()
    } else {
        escape_str(k)
    }
}

fn table_ref(block: Option<&str>, table: &str) -> String {
    match block {
        Some(b) => format!("{}::{}", b, table),
        None => table.to_string(),
    }
}

fn cell_ref(block: Option<&str>, table: Option<&str>, target: &CellRefTarget) -> String {
    if block.is_none() && table.is_none() {
        return match target {
            CellRefTarget::Range(c0, r0, c1, r1) => format!("{}:{}", addr(*c0, *r0), addr(*c1, *r1)),
            CellRefTarget::Cell(c, r) => addr(*c, *r),
            CellRefTarget::Whole => String::new(),
        };
    }
    let base = match table {
        Some(t) => table_ref(block, t),
        None => String::new(),
    };
    match target {
        CellRefTarget::Whole => format!("@{}", base),
        CellRefTarget::Cell(c, r) => format!("@{}:{}", base, addr(*c, *r)),
        CellRefTarget::Range(c0, r0, c1, r1) => {
            format!("@{}:{}:{}", base, addr(*c0, *r0), addr(*c1, *r1))
        }
    }
}

fn addr(col: u32, row: u32) -> String {
    format!("{}{}", col_to_letters(col), row + 1)
}

fn col_to_letters(mut col: u32) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    s
}

fn written_back(source: &str) -> Result<String, String> {
    match crate::interp::parse_program(source).map_err(|d| d.message)?.as_slice() {
        [Stmt::ExprStmt(e)] => expr(e),
        other => Err(format!("{source}: parsed as {other:?}, not one expression")),
    }
}

#[sapling::seed(expr)]
fn an_or_under_an_and_keeps_its_parentheses() -> Result<(), String> {
    crate::interp::is(written_back("(a | b) & c"), Ok("(a | b) & c".to_string()), "(a | b) & c written back")
}

#[sapling::breaks(an_or_under_an_and_keeps_its_parentheses)]
fn an_and_under_an_or_needs_none() -> Result<(), String> {
    crate::interp::is(written_back("a | b & c"), Ok("(a | b) & c".to_string()), "a | b & c written back")
}

fn statement_written_back(source: &str) -> Result<String, String> {
    match crate::interp::parse_program(source).map_err(|d| d.message)?.as_slice() {
        [s] => stmt(s, 0),
        other => Err(format!("{source}: parsed as {other:?}, not one statement")),
    }
}

#[sapling::seed(stmt)]
fn a_rust_line_is_written_back_with_its_semicolon_and_its_word_not() -> Result<(), String> {
    crate::interp::is(statement_written_back("let m = !x && not y;"), Ok("let m = !x && not y;".to_string()), "let m = !x && not y; written back")
}

#[sapling::seed(stmt)]
fn an_if_used_as_a_value_is_written_back_with_its_else_if_chain() -> Result<(), String> {
    let line = "let s = if a { 1 } else if b { -x } else { 3 }";
    crate::interp::is(statement_written_back(line), Ok(line.to_string()), "an else if chain in a let written back")
}

#[sapling::breaks(an_if_used_as_a_value_is_written_back_with_its_else_if_chain)]
fn a_branch_of_two_lines_is_written_back_over_lines() -> Result<(), String> {
    let line = "let s = if a {\n    let t = 1\n    t\n} else if b { -x } else { 3 }";
    crate::interp::is(statement_written_back(line), Ok("let s = if a { t } else if b { -x } else { 3 }".to_string()), "a two-line branch in a let written back")
}

#[sapling::breaks(a_rust_line_is_written_back_with_its_semicolon_and_its_word_not)]
fn a_cordial_line_is_written_back_with_bangs_and_no_semicolon() -> Result<(), String> {
    crate::interp::is(statement_written_back("let m = !x && not y"), Ok("let m = !x && not y;".to_string()), "let m = !x && not y written back")
}
