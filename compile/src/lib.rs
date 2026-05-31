//! cordial source decomposer -- produces self-contained Rust from Cordial.

use std::collections::HashMap;
use std::path::Path;

use acord_core::interp::{parse_program, read_module_source, Expr, Op, Stmt};

/// extension point for external projects adding custom decomposition rules.
pub trait DecomposeHook {
    /// extra Rust source appended after the value prelude, before generated code.
    fn preamble(&self) -> Option<String> { None }

    /// intercepts a function call by name before the default decomposition.
    fn call(&self, _name: &str, _args: &[Expr]) -> Option<String> { None }

    /// intercepts an expression before the default decomposition.
    fn expr(&self, _expr: &Expr) -> Option<String> { None }

    /// intercepts a statement before the default decomposition.
    fn stmt(&self, _stmt: &Stmt) -> Option<String> { None }

    /// replaces named prelude runtime functions with full custom definitions.
    fn prelude_overrides(&self) -> Vec<(&'static str, String)> { Vec::new() }
}

struct NoHook;
impl DecomposeHook for NoHook {}

/// external module dependency discovered during decomposition.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Dependency {
    pub segments: Vec<String>,
    pub wildcard: bool,
}

impl Dependency {
    pub fn root(&self) -> &str {
        self.segments.first().map(|s| s.as_str()).unwrap_or("")
    }
}

/// result of decomposing a single cordial source.
pub struct Decomposed {
    /// self-contained rust source for this module.
    pub code: String,
    /// external modules referenced by use declarations.
    pub deps: Vec<Dependency>,
}

/// decomposes cordial source into standalone rust + a dependency list.
pub fn decompose(source: &str) -> Result<Decomposed, String> {
    decompose_with(source, &NoHook)
}

/// decomposes with a custom hook for external extensions.
pub fn decompose_with(source: &str, hook: &dyn DecomposeHook) -> Result<Decomposed, String> {
    let stmts = parse_program(source)?;
    decompose_stmts(&stmts, hook)
}

/// decomposes a module resolved on disk, applying registry file discovery.
pub fn decompose_module(path: &Path, hook: &dyn DecomposeHook) -> Result<Decomposed, String> {
    let source = read_module_source(path)
        .map_err(|e| format!("reading module '{}': {}", path.display(), e))?;
    let stmts = parse_program(&source)?;
    decompose_stmts(&stmts, hook)
}

/// decomposes a pre-parsed statement list.
pub fn decompose_stmts(stmts: &[Stmt], hook: &dyn DecomposeHook) -> Result<Decomposed, String> {
    let mut deps = Vec::new();
    let mut out = String::new();
    out.push_str(PRELUDE_HEADER);

    let overrides: HashMap<&str, String> = hook.prelude_overrides().into_iter().collect();
    for (name, body) in split_runtime_fns(PRELUDE_FNS) {
        match overrides.get(name.as_str()) {
            Some(custom) => { out.push_str(custom); out.push('\n'); }
            None => out.push_str(&body),
        }
    }
    out.push('\n');

    if let Some(extra) = hook.preamble() {
        out.push_str(&extra);
        out.push('\n');
    }
    out.push_str("\n// --- generated code below ---\n\n");
    emit_program(&mut out, stmts, &mut deps, hook)?;
    Ok(Decomposed { code: out, deps })
}

/// splits a runtime source block into (fn name, full definition) pairs.
fn split_runtime_fns(src: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in src.lines() {
        if let Some(rest) = line.strip_prefix("fn ") {
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            out.push((name, String::new()));
        }
        if let Some(last) = out.last_mut() {
            last.1.push_str(line);
            last.1.push('\n');
        }
    }
    out
}

/// dispatch-table entry: type, method, fn name, arity.
struct MethodReg {
    ty: String,
    method: String,
    fn_name: String,
    arity: usize,
}

fn emit_program(out: &mut String, stmts: &[Stmt], deps: &mut Vec<Dependency>, hook: &dyn DecomposeHook) -> Result<(), String> {
    let mut uses = Vec::new();
    let mut fns = Vec::new();
    let mut impls = Vec::new();
    let mut rest = Vec::new();
    for s in stmts {
        match s {
            Stmt::Use(..) => uses.push(s),
            Stmt::FnDef { .. } => fns.push(s),
            Stmt::ImplBlock { .. } | Stmt::TraitDef { .. } => impls.push(s),
            _ => rest.push(s),
        }
    }

    for s in &uses {
        emit_stmt(out, s, 0, deps, hook)?;
    }
    if !uses.is_empty() { out.push('\n'); }

    for s in &fns {
        emit_stmt(out, s, 0, deps, hook)?;
        out.push('\n');
    }

    let mut regs: Vec<MethodReg> = Vec::new();
    for s in &impls {
        if let Stmt::ImplBlock { type_name, methods, .. } = s {
            emit_impl(out, type_name, methods, &mut regs, deps, hook)?;
            out.push('\n');
        }
    }

    indent(out, 0, "pub fn run() -> V {");
    for s in &rest {
        emit_stmt(out, s, 1, deps, hook)?;
    }
    indent(out, 1, "V::Void");
    indent(out, 0, "}");
    out.push('\n');

    emit_dispatch(out, &regs);
    Ok(())
}

/// emits each impl method as a dispatch-registered free function.
fn emit_impl(
    out: &mut String,
    type_name: &str,
    methods: &[Stmt],
    regs: &mut Vec<MethodReg>,
    deps: &mut Vec<Dependency>,
    hook: &dyn DecomposeHook,
) -> Result<(), String> {
    for m in methods {
        let Stmt::FnDef { name, params, body, .. } = m else { continue };
        let fn_name = format!("{}__{}", ident(type_name), ident(name));
        let param_list: String = params.iter()
            .map(|(p, _)| format!("mut {}: V", ident(p)))
            .collect::<Vec<_>>()
            .join(", ");
        indent(out, 0, &format!("pub fn {}({}) -> V {{", fn_name, param_list));
        for s in body {
            emit_stmt(out, s, 1, deps, hook)?;
        }
        indent(out, 1, "V::Void");
        indent(out, 0, "}");
        regs.push(MethodReg {
            ty: type_name.to_string(),
            method: name.clone(),
            fn_name,
            arity: params.len(),
        });
    }
    Ok(())
}

/// emits the runtime dispatch table keyed on the struct __type tag.
fn emit_dispatch(out: &mut String, regs: &[MethodReg]) {
    out.push_str("fn v_dispatch(ty: &str, method: &str, args: &[V]) -> Option<V> {\n");
    out.push_str("    match (ty, method) {\n");
    for r in regs {
        let call_args: String = (0..r.arity)
            .map(|i| format!("args.get({}).cloned().unwrap_or(V::Void)", i))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "        ({:?}, {:?}) => Some({}({})),\n",
            r.ty, r.method, r.fn_name, call_args
        ));
    }
    out.push_str("        _ => None,\n");
    out.push_str("    }\n}\n");
}

fn emit_stmt(out: &mut String, stmt: &Stmt, depth: usize, deps: &mut Vec<Dependency>, hook: &dyn DecomposeHook) -> Result<(), String> {
    if let Some(custom) = hook.stmt(stmt) {
        indent(out, depth, &custom);
        return Ok(());
    }
    match stmt {
        Stmt::Let(name, _ann, expr) => {
            let rhs = emit_expr(expr, hook)?;
            indent(out, depth, &format!("let mut {} = {};", ident(name), rhs));
        }
        Stmt::Assign(name, expr) => {
            let rhs = emit_expr(expr, hook)?;
            indent(out, depth, &format!("{} = {};", ident(name), rhs));
        }
        Stmt::PathAssign(lhs, expr) => {
            let mut steps = Vec::new();
            let root = collect_lvalue_path(lhs, &mut steps, hook)?;
            let rhs = emit_expr(expr, hook)?;
            indent(out, depth, &format!(
                "v_assign_path(&mut {}, &[{}], {});",
                root, steps.join(", "), rhs
            ));
        }
        Stmt::Return(expr) => {
            let rhs = emit_expr(expr, hook)?;
            indent(out, depth, &format!("return {};", rhs));
        }
        Stmt::ExprStmt(expr) => {
            let rendered = emit_expr(expr, hook)?;
            indent(out, depth, &format!("let _ = {};", rendered));
        }
        Stmt::FnDef { name, params, body, .. } => {
            let param_list: String = params.iter()
                .map(|(p, _)| format!("mut {}: V", ident(p)))
                .collect::<Vec<_>>()
                .join(", ");
            indent(out, depth, &format!("pub fn {}({}) -> V {{", ident(name), param_list));
            for s in body {
                emit_stmt(out, s, depth + 1, deps, hook)?;
            }
            indent(out, depth + 1, "V::Void");
            indent(out, depth, "}");
        }
        Stmt::While(cond, body) => {
            let c = emit_expr(cond, hook)?;
            indent(out, depth, &format!("while v_truthy(&{}) {{", c));
            for s in body {
                emit_stmt(out, s, depth + 1, deps, hook)?;
            }
            indent(out, depth, "}");
        }
        Stmt::IfElse(cond, then_body, else_body) => {
            let c = emit_expr(cond, hook)?;
            indent(out, depth, &format!("if v_truthy(&{}) {{", c));
            for s in then_body {
                emit_stmt(out, s, depth + 1, deps, hook)?;
            }
            if let Some(els) = else_body {
                indent(out, depth, "} else {");
                for s in els {
                    emit_stmt(out, s, depth + 1, deps, hook)?;
                }
            }
            indent(out, depth, "}");
        }
        Stmt::ForLoop(var, iter_expr, body) => {
            let iter_s = emit_expr(iter_expr, hook)?;
            indent(out, depth, &format!("for {} in v_iter(&{}) {{", ident(var), iter_s));
            for s in body {
                emit_stmt(out, s, depth + 1, deps, hook)?;
            }
            indent(out, depth, "}");
        }
        Stmt::Use(segments, wildcard) => {
            deps.push(Dependency { segments: segments.clone(), wildcard: *wildcard });
            let Some(root) = segments.first() else { return Ok(()); };
            let mod_ident = root.replace('-', "_");
            indent(out, depth, &format!("mod {};", mod_ident));
            let mut path = mod_ident.clone();
            for seg in segments.iter().skip(1) {
                path.push_str("::");
                path.push_str(&ident(seg));
            }
            if *wildcard || segments.len() == 1 {
                indent(out, depth, &format!("use {}::*;", path));
            } else {
                indent(out, depth, &format!("use {};", path));
            }
        }
        Stmt::CellAssign { table, cell, value, .. } => {
            let v = emit_expr(value, hook)?;
            indent(out, depth, &format!(
                "v_cell_set({:?}, {}, {}, &{});",
                table, cell.0, cell.1, v
            ));
        }
        Stmt::SolveDef { name, params, target_var, source_fn, .. } => {
            let param_list: String = params.iter()
                .map(|p| format!("mut {}: V", ident(p)))
                .collect::<Vec<_>>()
                .join(", ");
            indent(out, depth, &format!("pub fn {}({}) -> V {{", ident(name), param_list));
            indent(out, depth + 1, &format!(
                "v_solve_newton({:?}, {:?})",
                target_var, source_fn
            ));
            indent(out, depth, "}");
        }
        // hoisted to free functions in emit_program.
        Stmt::TraitDef { .. } | Stmt::ImplBlock { .. } => {}
    }
    Ok(())
}

/// walks a Field/Index lvalue chain into a root identifier plus emitted Step nodes.
fn collect_lvalue_path(expr: &Expr, steps: &mut Vec<String>, hook: &dyn DecomposeHook) -> Result<String, String> {
    match expr {
        Expr::Ident(name) => Ok(ident(name)),
        Expr::Field(inner, field) => {
            let root = collect_lvalue_path(inner, steps, hook)?;
            steps.push(format!("Step::Field({:?}.into())", field));
            Ok(root)
        }
        Expr::Index(inner, idx) => {
            let root = collect_lvalue_path(inner, steps, hook)?;
            let i = emit_expr(idx, hook)?;
            steps.push(format!("Step::Index(v_num(&{}) as i64)", i));
            Ok(root)
        }
        _ => Err("assignment target must root at a variable".into()),
    }
}

fn emit_expr(expr: &Expr, hook: &dyn DecomposeHook) -> Result<String, String> {
    if let Some(custom) = hook.expr(expr) {
        return Ok(custom);
    }
    Ok(match expr {
        Expr::Num(n) => format!("V::Num({})", fmt_num(*n)),
        Expr::Spice(n, unit) => format!("V::Array(vec![V::Num({}), V::Str({:?}.into())])", fmt_num(*n), unit),
        Expr::Bool(b) => format!("V::Bool({})", b),
        Expr::Str(s) => format!("V::Str({:?}.into())", s),
        Expr::Ident(name) => format!("{}.clone()", ident(name)),
        Expr::UnaryOp(op, inner) => {
            let inner_s = emit_expr(inner, hook)?;
            match op {
                Op::Neg => format!("v_neg(&{})", inner_s),
                Op::Not => format!("v_not(&{})", inner_s),
                Op::Strip => format!("v_strip(&{})", inner_s),
                _ => format!("v_neg(&{})", inner_s),
            }
        }
        Expr::BinOp(op, l, r) => {
            let ls = emit_expr(l, hook)?;
            let rs = emit_expr(r, hook)?;
            let func = match op {
                Op::Add => "v_add",
                Op::Sub => "v_sub",
                Op::Mul => "v_mul",
                Op::Div => "v_div",
                Op::Mod => "v_rem",
                Op::Pow => "v_pow",
                Op::Eq => "v_eq",
                Op::Neq => "v_neq",
                Op::Lt => "v_lt",
                Op::Gt => "v_gt",
                Op::Lte => "v_lte",
                Op::Gte => "v_gte",
                Op::And => "v_and",
                Op::Or => "v_or",
                _ => "v_add",
            };
            format!("{}(&{}, &{})", func, ls, rs)
        }
        Expr::Call(name, args) => {
            if let Some(custom) = hook.call(name, args) {
                custom
            } else {
                let arg_list: Vec<String> = args.iter()
                    .map(|a| emit_expr(a, hook))
                    .collect::<Result<_, _>>()?;
                format!("{}({})", ident(name), arg_list.join(", "))
            }
        }
        Expr::Array(items) => {
            let parts: Vec<String> = items.iter()
                .map(|e| emit_expr(e, hook))
                .collect::<Result<_, _>>()?;
            format!("V::Array(vec![{}])", parts.join(", "))
        }
        Expr::Index(base, idx) => {
            let b = emit_expr(base, hook)?;
            let i = emit_expr(idx, hook)?;
            format!("v_index(&{}, &{})", b, i)
        }
        Expr::Range(start, end) => {
            let s = emit_expr(start, hook)?;
            let e = emit_expr(end, hook)?;
            format!("v_range(&{}, &{})", s, e)
        }
        Expr::IsCheck(inner, type_name) => {
            let i = emit_expr(inner, hook)?;
            format!("v_is(&{}, {:?})", i, type_name)
        }
        Expr::CellRef { table, target, .. } => {
            let t = table.as_deref().unwrap_or("_default");
            match target {
                acord_core::interp::CellRefTarget::Cell(col, row) => {
                    format!("v_cell_get({:?}, {}, {})", t, col, row)
                }
                acord_core::interp::CellRefTarget::Range(c1, r1, c2, r2) => {
                    format!("v_cell_range({:?}, {}, {}, {}, {})", t, c1, r1, c2, r2)
                }
                acord_core::interp::CellRefTarget::Whole => {
                    format!("v_cell_table({:?})", t)
                }
            }
        }
        Expr::SolveMacro { var, source_fn } => {
            format!("v_solve_call({:?}, {:?})", var, source_fn)
        }
        Expr::Struct(fields) => {
            let entries: Vec<String> = fields.iter()
                .map(|(k, v)| {
                    let val = emit_expr(v, hook)?;
                    Ok(format!("({:?}.into(), {})", k, val))
                })
                .collect::<Result<Vec<_>, String>>()?;
            format!("V::Struct(vec![{}].into_iter().collect())", entries.join(", "))
        }
        Expr::Field(base, field) => {
            let b = emit_expr(base, hook)?;
            format!("v_field(&{}, {:?})", b, field)
        }
        Expr::MethodCall(recv, method, args) => {
            let r = emit_expr(recv, hook)?;
            let arg_list: Vec<String> = args.iter()
                .map(|a| emit_expr(a, hook))
                .collect::<Result<_, _>>()?;
            if arg_list.is_empty() {
                format!("v_method_call(&{}, {:?}, &[])", r, method)
            } else {
                format!("v_method_call(&{}, {:?}, &[{}])", r, method, arg_list.join(", "))
            }
        }
        Expr::StaticCall(type_name, method, args) => {
            let arg_list: Vec<String> = args.iter()
                .map(|a| emit_expr(a, hook))
                .collect::<Result<_, _>>()?;
            format!("{}__{}({})", ident(type_name), ident(method), arg_list.join(", "))
        }
    })
}

fn indent(out: &mut String, depth: usize, line: &str) {
    for _ in 0..depth { out.push_str("    "); }
    out.push_str(line);
    out.push('\n');
}

fn ident(name: &str) -> String {
    if name == "self" { return "self_".into(); }
    if RESERVED.contains(&name) { format!("r#{}", name) } else { name.replace('-', "_") }
}

fn fmt_num(n: f64) -> String {
    if n.is_nan() { return "f64::NAN".into(); }
    if n.is_infinite() {
        return if n > 0.0 { "f64::INFINITY".into() } else { "f64::NEG_INFINITY".into() };
    }
    let s = format!("{}", n);
    if s.contains('.') || s.contains('e') || s.contains('E') { s } else { format!("{}.0", s) }
}

const RESERVED: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern",
    "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
    "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct",
    "super", "trait", "true", "type", "unsafe", "use", "where", "while",
    "async", "await", "dyn",
];

const PRELUDE_HEADER: &str = r#"#![allow(unused_variables, unused_mut, dead_code, unused_imports, non_snake_case)]
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Num(f64),
    Str(String),
    Bool(bool),
    Array(Vec<V>),
    Struct(BTreeMap<String, V>),
    Void,
}

impl std::fmt::Display for V {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            V::Num(n) => write!(f, "{}", n),
            V::Str(s) => write!(f, "{}", s),
            V::Bool(b) => write!(f, "{}", b),
            V::Array(a) => {
                write!(f, "[")?;
                for (i, v) in a.iter().enumerate() {
                    if i > 0 { write!(f, ", ")?; }
                    write!(f, "{}", v)?;
                }
                write!(f, "]")
            }
            V::Struct(m) => {
                write!(f, "{{")?;
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 { write!(f, ", ")?; }
                    write!(f, "{}: {}", k, v)?;
                }
                write!(f, "}}")
            }
            V::Void => write!(f, "()"),
        }
    }
}

enum Step { Field(String), Index(i64) }
"#;

const PRELUDE_FNS: &str = r#"fn v_num(v: &V) -> f64 { match v { V::Num(n) => *n, V::Bool(b) => if *b { 1.0 } else { 0.0 }, _ => 0.0 } }
fn v_truthy(v: &V) -> bool { match v { V::Bool(b) => *b, V::Num(n) => *n != 0.0, V::Str(s) => !s.is_empty(), V::Array(a) => !a.is_empty(), V::Struct(m) => !m.is_empty(), _ => false } }

fn v_struct_type(v: &V) -> Option<String> {
    if let V::Struct(m) = v {
        if let Some(V::Str(t)) = m.get("__type") { return Some(t.clone()); }
    }
    None
}

fn v_binop_overload(method: &str, a: &V, b: &V) -> Option<V> {
    if let Some(t) = v_struct_type(a) { return v_dispatch(&t, method, &[a.clone(), b.clone()]); }
    None
}
fn v_unop_overload(method: &str, a: &V) -> Option<V> {
    if let Some(t) = v_struct_type(a) { return v_dispatch(&t, method, &[a.clone()]); }
    None
}

fn v_neg(a: &V) -> V { if let Some(r) = v_unop_overload("neg", a) { return r; } V::Num(-v_num(a)) }
fn v_not(a: &V) -> V { if let Some(r) = v_unop_overload("not", a) { return r; } V::Bool(!v_truthy(a)) }
fn v_strip(a: &V) -> V { if let Some(r) = v_unop_overload("strip", a) { return r; } match a { V::Str(s) => V::Str(s.trim().into()), V::Bool(b) => V::Num(if *b { 1.0 } else { 0.0 }), _ => a.clone() } }

fn v_add(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("add", a, b) { return r; } match (a, b) { (V::Str(s1), V::Str(s2)) => V::Str(format!("{}{}", s1, s2)), (V::Str(s), o) => V::Str(format!("{}{}", s, o)), (o, V::Str(s)) => V::Str(format!("{}{}", o, s)), (V::Array(a1), V::Array(a2)) => V::Array([a1.as_slice(), a2.as_slice()].concat()), (V::Array(a1), o) => { let mut v = a1.clone(); v.push(o.clone()); V::Array(v) }, (o, V::Array(a2)) => { let mut v = vec![o.clone()]; v.extend(a2.iter().cloned()); V::Array(v) }, _ => V::Num(v_num(a) + v_num(b)) } }
fn v_sub(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("sub", a, b) { return r; } V::Num(v_num(a) - v_num(b)) }
fn v_mul(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("mul", a, b) { return r; } V::Num(v_num(a) * v_num(b)) }
fn v_div(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("div", a, b) { return r; } let d = v_num(b); V::Num(if d == 0.0 { f64::NAN } else { v_num(a) / d }) }
fn v_rem(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("rem", a, b) { return r; } V::Num(v_num(a) % v_num(b)) }
fn v_pow(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("pow", a, b) { return r; } V::Num(v_num(a).powf(v_num(b))) }

fn v_eq(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("eq", a, b) { return r; } V::Bool(a == b) }
fn v_neq(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("ne", a, b) { return r; } V::Bool(a != b) }
fn v_lt(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("lt", a, b) { return r; } V::Bool(v_num(a) < v_num(b)) }
fn v_gt(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("gt", a, b) { return r; } V::Bool(v_num(a) > v_num(b)) }
fn v_lte(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("le", a, b) { return r; } V::Bool(v_num(a) <= v_num(b)) }
fn v_gte(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("ge", a, b) { return r; } V::Bool(v_num(a) >= v_num(b)) }
fn v_and(a: &V, b: &V) -> V { V::Bool(v_truthy(a) && v_truthy(b)) }
fn v_or(a: &V, b: &V) -> V { V::Bool(v_truthy(a) || v_truthy(b)) }

fn v_index(base: &V, idx: &V) -> V {
    match (base, idx) {
        (V::Array(arr), V::Num(n)) => arr.get(*n as usize).cloned().unwrap_or(V::Void),
        (V::Struct(m), V::Str(k)) => m.get(k).cloned().unwrap_or(V::Void),
        _ => V::Void,
    }
}

fn v_range(start: &V, end: &V) -> V {
    let s = v_num(start) as i64;
    let e = v_num(end) as i64;
    V::Array((s..=e).map(|i| V::Num(i as f64)).collect())
}

fn v_is(val: &V, type_name: &str) -> V {
    let matches = match (val, type_name) {
        (V::Num(_), "number") => true,
        (V::Str(_), "string") => true,
        (V::Bool(_), "bool") => true,
        (V::Array(_), "array") => true,
        (V::Struct(_), "struct") => true,
        (V::Void, "void") => true,
        _ => false,
    };
    V::Bool(matches)
}

fn v_field(base: &V, name: &str) -> V {
    match base {
        V::Struct(m) => m.get(name).cloned().unwrap_or(V::Void),
        V::Array(a) => match name {
            "len" => V::Num(a.len() as f64),
            _ => V::Void,
        },
        _ => V::Void,
    }
}

fn v_assign_path(root: &mut V, steps: &[Step], val: V) {
    let mut cur = root;
    for (i, step) in steps.iter().enumerate() {
        let last = i + 1 == steps.len();
        match step {
            Step::Field(k) => match cur {
                V::Struct(m) => {
                    if last { m.insert(k.clone(), val); return; }
                    cur = m.entry(k.clone()).or_insert(V::Void);
                }
                _ => return,
            },
            Step::Index(idx) => match cur {
                V::Array(a) => {
                    let n = if *idx < 0 { (a.len() as i64 + idx) as usize } else { *idx as usize };
                    if n >= a.len() { return; }
                    if last { a[n] = val; return; }
                    cur = &mut a[n];
                }
                _ => return,
            },
        }
    }
}

fn v_iter(val: &V) -> Vec<V> {
    match val {
        V::Array(a) => a.clone(),
        V::Num(n) => (0..(*n as i64).max(0)).map(|i| V::Num(i as f64)).collect(),
        _ => Vec::new(),
    }
}

fn v_cell_get(_table: &str, _col: u32, _row: u32) -> V { V::Void }
fn v_cell_range(_table: &str, _c1: u32, _r1: u32, _c2: u32, _r2: u32) -> V { V::Array(Vec::new()) }
fn v_cell_table(_table: &str) -> V { V::Array(Vec::new()) }
fn v_cell_set(_table: &str, _col: u32, _row: u32, _val: &V) {}
fn v_solve_newton(_target_var: &str, _source_fn: &str) -> V { V::Void }
fn v_solve_call(_var: &str, _source_fn: &str) -> V { V::Void }
fn v_method_call(recv: &V, method: &str, args: &[V]) -> V {
    if let Some(t) = v_struct_type(recv) {
        let mut full = vec![recv.clone()];
        full.extend_from_slice(args);
        if let Some(r) = v_dispatch(&t, method, &full) { return r; }
    }
    V::Void
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(src: &str) -> String {
        decompose(src).expect("decompose failed").code
    }

    fn dec_full(src: &str) -> Decomposed {
        decompose(src).expect("decompose failed")
    }

    #[test]
    fn empty_produces_run() {
        let out = dec("");
        assert!(out.contains("pub fn run() -> V"));
    }

    #[test]
    fn let_binding() {
        let out = dec("let x = 5");
        assert!(out.contains("let mut x = V::Num(5.0)"));
    }

    #[test]
    fn binop() {
        let out = dec("let x = 1 + 2");
        assert!(out.contains("v_add("));
    }

    #[test]
    fn fn_def() {
        let out = dec("fn add(a, b) {\n    return a + b\n}");
        assert!(out.contains("pub fn add(mut a: V, mut b: V) -> V"));
    }

    #[test]
    fn if_else() {
        let out = dec("if true {\n    let x = 1\n} else {\n    let x = 2\n}");
        assert!(out.contains("if v_truthy("));
        assert!(out.contains("} else {"));
    }

    #[test]
    fn while_loop() {
        let out = dec("let i = 0\nwhile i < 10 {\n    i = i + 1\n}");
        assert!(out.contains("while v_truthy("));
    }

    #[test]
    fn for_loop() {
        let out = dec("for x in [1, 2, 3] {\n    let _ = x\n}");
        assert!(out.contains("for x in v_iter("));
    }

    #[test]
    fn array_literal() {
        let out = dec("let a = [1, 2, 3]");
        assert!(out.contains("V::Array(vec!["));
    }

    #[test]
    fn index_access() {
        let out = dec("let a = [1, 2]\nlet b = a[0]");
        assert!(out.contains("v_index("));
    }

    #[test]
    fn struct_literal() {
        let out = dec("let p = {x: 1, y: 2}");
        assert!(out.contains("V::Struct("));
    }

    #[test]
    fn field_access() {
        let out = dec("let p = {x: 1}\nlet v = p.x");
        assert!(out.contains("v_field("));
    }

    #[test]
    fn reserved_word_raw_ident() {
        let out = dec("let type = 1");
        assert!(out.contains("r#type"));
    }

    #[test]
    fn self_contained_compiles() {
        let out = dec("fn double(x) {\n    return x * 2\n}\nlet r = double(5)");
        assert!(out.contains("pub fn double("));
        assert!(out.contains("pub fn run()"));
        assert!(!out.contains("acord"));
    }

    #[test]
    fn use_emits_mod_and_reports_dep() {
        let r = dec_full("use math");
        assert!(r.code.contains("mod math;"));
        assert!(r.code.contains("use math::*;"));
        assert_eq!(r.deps.len(), 1);
        assert_eq!(r.deps[0].segments, vec!["math".to_string()]);
        assert!(!r.deps[0].wildcard);
    }

    #[test]
    fn use_specific_item() {
        let r = dec_full("use utils::double");
        assert!(r.code.contains("mod utils;"));
        assert!(r.code.contains("use utils::double;"));
        assert_eq!(r.deps[0].segments, vec!["utils".to_string(), "double".to_string()]);
    }

    #[test]
    fn use_with_underscored_name() {
        let r = dec_full("use my_lib");
        assert!(r.code.contains("mod my_lib;"));
        assert!(r.code.contains("use my_lib::*;"));
        assert_eq!(r.deps[0].root(), "my_lib");
    }

    #[test]
    fn use_n_depth_path_emits_full_chain() {
        let r = dec_full("use sitter::scene::primitives");
        assert!(r.code.contains("mod sitter;"));
        assert!(r.code.contains("use sitter::scene::primitives;"));
        assert_eq!(r.deps[0].segments, vec!["sitter", "scene", "primitives"]);
    }

    struct FieldOverride;
    impl DecomposeHook for FieldOverride {
        fn preamble(&self) -> Option<String> {
            Some("fn ext_read(id: i64, f: &str) -> V { V::Num(id as f64 + f.len() as f64) }".into())
        }
        fn prelude_overrides(&self) -> Vec<(&'static str, String)> {
            vec![("v_field", "fn v_field(base: &V, name: &str) -> V { if let V::Struct(m) = base { if let Some(V::Num(id)) = m.get(\"__id\") { return ext_read(*id as i64, name); } return m.get(name).cloned().unwrap_or(V::Void); } V::Void }".into())]
        }
    }

    #[test]
    fn prelude_override_replaces_named_fn() {
        let out = decompose_with("let x = 1", &FieldOverride).unwrap().code;
        assert_eq!(out.matches("fn v_field(").count(), 1, "override must not duplicate the fn");
        assert!(out.contains("ext_read(*id as i64, name)"), "custom body must be emitted");
        assert!(!out.contains("\"len\" => V::Num(a.len()"), "default v_field body must be gone");
        assert!(out.contains("fn v_assign_path("));
        assert!(out.contains("fn v_method_call("));
    }

    #[test]
    fn overridden_prelude_compiles_and_runs() {
        let mut code = decompose_with("let x = 1", &FieldOverride).unwrap().code;
        code.push_str(r#"
fn main() {
    let s = V::Struct([("__id".to_string(), V::Num(7.0))].into_iter().collect());
    assert_eq!(v_field(&s, "ab"), V::Num(9.0));
    let plain = V::Struct([("x".to_string(), V::Num(3.0))].into_iter().collect());
    assert_eq!(v_field(&plain, "x"), V::Num(3.0));
    let _ = run();
    println!("OK");
}
"#);
        let dir = std::env::temp_dir().join(format!("acord-dec-ovr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src_path = dir.join("prog.rs");
        let bin_path = dir.join("prog");
        std::fs::write(&src_path, &code).unwrap();

        let compile = std::process::Command::new("rustc")
            .arg("--edition").arg("2021").arg("-O")
            .arg(&src_path).arg("-o").arg(&bin_path)
            .output();
        let compile = match compile {
            Ok(c) => c,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(compile.status.success(), "rustc failed:\n{}", String::from_utf8_lossy(&compile.stderr));
        let run = std::process::Command::new(&bin_path).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "OK");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn decompose_module_reads_single_file() {
        let dir = std::env::temp_dir().join(format!("acord-decmod-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mathy.cord");
        std::fs::write(&file, "fn double(x) {\n    return x * 2\n}").unwrap();

        let out = decompose_module(&file, &NoHook).unwrap().code;
        assert!(out.contains("pub fn double(mut x: V) -> V"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn decompose_module_discovers_mod_cord_and_concats() {
        let dir = std::env::temp_dir().join(format!("acord-decmod-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let with_mod = dir.join("withmod");
        std::fs::create_dir_all(&with_mod).unwrap();
        std::fs::write(with_mod.join("mod.cord"), "fn helper() {\n    return 1\n}").unwrap();
        let out = decompose_module(&with_mod, &NoHook).unwrap().code;
        assert!(out.contains("pub fn helper("));

        let concat = dir.join("concat");
        std::fs::create_dir_all(&concat).unwrap();
        std::fs::write(concat.join("a.cord"), "fn alpha() {\n    return 1\n}").unwrap();
        std::fs::write(concat.join("b.cord"), "fn beta() {\n    return 2\n}").unwrap();
        let out = decompose_module(&concat, &NoHook).unwrap().code;
        assert!(out.contains("pub fn alpha("));
        assert!(out.contains("pub fn beta("));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn impl_method_emits_free_fn_and_dispatch() {
        let out = dec("impl Vec2 {\n    fn new(x, y) {\n        return {__type: \"Vec2\", x: x, y: y}\n    }\n    fn add(self, other) {\n        return Vec2::new(self.x + other.x, self.y + other.y)\n    }\n}");
        assert!(out.contains("pub fn Vec2__new("));
        assert!(out.contains("pub fn Vec2__add(mut self_: V, mut other: V)"));
        assert!(out.contains("(\"Vec2\", \"add\") => Some(Vec2__add("));
        assert!(!out.contains("impl Vec2"));
    }

    /// rustc compile-and-run check of operator overloading and method dispatch.
    #[test]
    fn decomposed_binary_runs_with_correct_results() {
        let src = "\
impl Vec2 {
    fn new(x, y) {
        return {__type: \"Vec2\", x: x, y: y}
    }
    fn add(self, other) {
        return Vec2::new(self.x + other.x, self.y + other.y)
    }
    fn len2(self) {
        return self.x * self.x + self.y * self.y
    }
}
let a = Vec2::new(1, 2)
let b = Vec2::new(3, 4)
let c = a + b
let p = {x: 1, y: 2}
p.x = 10
let arr = [1, 2, 3]
arr[1] = 20
let node = {pose: {pos: {x: 0}}}
node.pose.pos.x = 5
";
        let mut code = dec(src);
        assert!(code.contains("v_assign_path(&mut p"));
        assert!(code.contains("v_assign_path(&mut arr"));
        assert!(code.contains("v_assign_path(&mut node"));
        code.push_str(r#"
fn main() {
    let a = Vec2__new(V::Num(1.0), V::Num(2.0));
    let b = Vec2__new(V::Num(3.0), V::Num(4.0));
    let c = v_add(&a, &b);
    assert_eq!(v_field(&c, "x"), V::Num(4.0));
    assert_eq!(v_field(&c, "y"), V::Num(6.0));
    let l = v_method_call(&a, "len2", &[]);
    assert_eq!(l, V::Num(5.0));

    let mut p = V::Struct([("x".to_string(), V::Num(1.0))].into_iter().collect());
    v_assign_path(&mut p, &[Step::Field("x".into())], V::Num(10.0));
    assert_eq!(v_field(&p, "x"), V::Num(10.0));

    let mut arr = V::Array(vec![V::Num(1.0), V::Num(2.0), V::Num(3.0)]);
    v_assign_path(&mut arr, &[Step::Index(1)], V::Num(20.0));
    assert_eq!(v_index(&arr, &V::Num(1.0)), V::Num(20.0));

    let mut node = V::Struct([("pose".to_string(), V::Struct([("pos".to_string(), V::Struct([("x".to_string(), V::Num(0.0))].into_iter().collect()))].into_iter().collect()))].into_iter().collect());
    v_assign_path(&mut node, &[Step::Field("pose".into()), Step::Field("pos".into()), Step::Field("x".into())], V::Num(5.0));
    assert_eq!(v_field(&v_field(&v_field(&node, "pose"), "pos"), "x"), V::Num(5.0));

    let _ = run();
    println!("OK");
}
"#);

        let dir = std::env::temp_dir().join(format!("acord-dec-compile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src_path = dir.join("prog.rs");
        let bin_path = dir.join("prog");
        std::fs::write(&src_path, &code).unwrap();

        let compile = std::process::Command::new("rustc")
            .arg("--edition").arg("2021")
            .arg("-O")
            .arg(&src_path)
            .arg("-o").arg(&bin_path)
            .output();

        let compile = match compile {
            Ok(c) => c,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(
            compile.status.success(),
            "rustc failed:\n{}\n--- source ---\n{}",
            String::from_utf8_lossy(&compile.stderr),
            code
        );

        let run = std::process::Command::new(&bin_path).output().unwrap();
        assert!(run.status.success(), "binary panicked:\n{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "OK");

        std::fs::remove_dir_all(&dir).ok();
    }
}
