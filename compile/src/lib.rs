//! cordial source decomposer -- produces self-contained Rust from Cordial.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use std::cell::RefCell;

use acord_core::interp::{parse_program, read_module_source, CompiledDispatch, Expr, Op, Stmt};

struct Ctx<'a> {
    hook: &'a dyn DecomposeHook,
    user_fns: HashSet<String>,
    dashu: bool,
}

fn source_enables_dashu(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| {
        matches!(s, Stmt::Use(segs, _)
            if segs.len() == 1 && matches!(segs[0].as_str(), "dashu" | "bignum" | "complex"))
    })
}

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

pub struct Decomposed {
    pub code: String,
    pub deps: Vec<Dependency>,
    pub needs_dashu: bool,
    pub crate_deps: Vec<String>,
}

fn external_crates(stmts: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    for s in stmts {
        if let Stmt::Use(segs, _) = s {
            if segs.first().map(|s| s.as_str()) == Some("crate") && segs.len() >= 2 {
                let name = segs[1].clone();
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
    }
    out
}

/// decomposes cordial source into standalone rust + a dependency list.
pub fn decompose(source: &str) -> Result<Decomposed, String> {
    decompose_with(source, &NoHook)
}

/// decomposes with a custom hook for external extensions.
pub fn decompose_with(source: &str, hook: &dyn DecomposeHook) -> Result<Decomposed, String> {
    let stmts = parse_program(source).map_err(|e| e.to_string())?;
    decompose_stmts(&stmts, hook)
}

pub fn decompose_module(path: &Path, hook: &dyn DecomposeHook) -> Result<Decomposed, String> {
    let source = read_module_source(path)
        .map_err(|e| format!("reading module '{}': {}", path.display(), e))?;
    let stmts = parse_program(&source).map_err(|e| e.to_string())?;
    decompose_stmts(&stmts, hook)
}

pub fn decompose_library(source: &str) -> Result<Decomposed, String> {
    let stmts = parse_program(source).map_err(|e| e.to_string())?;
    let mut d = decompose_stmts(&stmts, &NoHook)?;
    d.code.push_str(&emit_library_shim(&stmts));
    Ok(d)
}

pub struct CompiledLibrary {
    lib: libloading::Library,
}

impl CompiledLibrary {
    pub unsafe fn load(path: &Path) -> Result<Self, String> {
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
        Ok(Self { lib })
    }

    pub fn call_num(&self, name: &str, args: &[f64]) -> Option<f64> {
        type CallNum = unsafe extern "C" fn(*const u8, usize, *const f64, usize, *mut f64) -> i32;
        let sym: libloading::Symbol<CallNum> = unsafe { self.lib.get(b"acord_call_num").ok()? };
        let mut out = 0.0f64;
        let ok = unsafe { sym(name.as_ptr(), name.len(), args.as_ptr(), args.len(), &mut out) };
        if ok == 1 { Some(out) } else { None }
    }
}

pub struct CompiledJit {
    lib: CompiledLibrary,
    compiled: HashMap<String, u64>,
    current: RefCell<HashMap<String, u64>>,
}

impl CompiledJit {
    pub fn new(lib: CompiledLibrary, compiled: HashMap<String, u64>) -> Self {
        let current = RefCell::new(compiled.clone());
        CompiledJit { lib, compiled, current }
    }

    pub fn set_current(&self, current: HashMap<String, u64>) {
        *self.current.borrow_mut() = current;
    }
}

impl CompiledDispatch for CompiledJit {
    fn call_num(&self, name: &str, args: &[f64]) -> Option<f64> {
        let baked = self.compiled.get(name)?;
        if self.current.borrow().get(name) != Some(baked) {
            return None;
        }
        self.lib.call_num(name, args)
    }
}

fn emit_library_shim(stmts: &[Stmt]) -> String {
    let mut fns: Vec<(&str, usize)> = Vec::new();
    for s in stmts {
        match s {
            Stmt::FnDef { name, params, .. } => fns.push((name, params.len())),
            Stmt::SolveDef { name, params, .. } => fns.push((name, params.len())),
            _ => {}
        }
    }
    let mut out = String::from("\n// --- library dispatch ---\n");
    out.push_str("pub fn __acord_dispatch(name: &str, args: &[V]) -> V {\n    match name {\n");
    for (name, arity) in &fns {
        let call_args: String = (0..*arity)
            .map(|i| format!("args.get({}).cloned().unwrap_or(V::Void)", i))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("        {:?} => {}({}),\n", name, ident(name), call_args));
    }
    out.push_str("        _ => V::Void,\n    }\n}\n");
    out.push_str("#[no_mangle]\npub extern \"C\" fn acord_call_num(name_ptr: *const u8, name_len: usize, args_ptr: *const f64, args_len: usize, out: *mut f64) -> i32 {\n");
    out.push_str("    let name = unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(name_ptr, name_len)) };\n");
    out.push_str("    let args: Vec<V> = if args_len == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(args_ptr, args_len) }.iter().map(|n| V::Num(*n)).collect() };\n");
    out.push_str("    match __acord_dispatch(name, &args) {\n");
    out.push_str("        V::Num(n) => { unsafe { *out = n; } 1 }\n");
    out.push_str("        _ => 0,\n");
    out.push_str("    }\n}\n");
    out
}

/// decomposes a pre-parsed statement list.
pub fn decompose_stmts(stmts: &[Stmt], hook: &dyn DecomposeHook) -> Result<Decomposed, String> {
    let dashu = source_enables_dashu(stmts);
    let mut deps = Vec::new();
    let mut out = String::new();
    if dashu {
        out.push_str(&dashu_header());
        out.push_str(DASHU_TOWER);
    } else {
        out.push_str(PRELUDE_HEADER);
    }

    let mut overrides: HashMap<&str, String> = hook.prelude_overrides().into_iter().collect();
    if dashu {
        for (name, body) in dashu_overrides() {
            overrides.entry(name).or_insert(body);
        }
    }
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
    Ok(Decomposed {
        code: out,
        deps,
        needs_dashu: source_enables_dashu(stmts),
        crate_deps: external_crates(stmts),
    })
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

    // collects user function and solve names.
    let mut user_fns = HashSet::new();
    for s in stmts {
        match s {
            Stmt::FnDef { name, .. } => { user_fns.insert(name.clone()); }
            Stmt::SolveDef { name, .. } => { user_fns.insert(name.clone()); }
            _ => {}
        }
    }
    let cx = Ctx { hook, user_fns, dashu: source_enables_dashu(stmts) };

    for s in &uses {
        emit_stmt(out, s, 0, deps, &cx)?;
    }
    if !uses.is_empty() { out.push('\n'); }

    for s in &fns {
        emit_stmt(out, s, 0, deps, &cx)?;
        out.push('\n');
    }

    let mut regs: Vec<MethodReg> = Vec::new();
    for s in &impls {
        if let Stmt::ImplBlock { type_name, methods, .. } = s {
            emit_impl(out, type_name, methods, &mut regs, deps, &cx)?;
            out.push('\n');
        }
    }

    indent(out, 0, "pub fn run() -> V {");
    for s in &rest {
        emit_stmt(out, s, 1, deps, &cx)?;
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
    cx: &Ctx,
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
            emit_stmt(out, s, 1, deps, cx)?;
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

fn emit_stmt(out: &mut String, stmt: &Stmt, depth: usize, deps: &mut Vec<Dependency>, cx: &Ctx) -> Result<(), String> {
    if let Some(custom) = cx.hook.stmt(stmt) {
        indent(out, depth, &custom);
        return Ok(());
    }
    match stmt {
        Stmt::Let(name, _ann, expr) => {
            let rhs = emit_expr(expr, cx)?;
            indent(out, depth, &format!("let mut {} = {};", ident(name), rhs));
        }
        Stmt::Assign(name, expr) => {
            let rhs = emit_expr(expr, cx)?;
            indent(out, depth, &format!("{} = {};", ident(name), rhs));
        }
        Stmt::PathAssign(lhs, expr) => {
            let mut steps = Vec::new();
            let root = collect_lvalue_path(lhs, &mut steps, cx)?;
            let rhs = emit_expr(expr, cx)?;
            indent(out, depth, &format!(
                "v_assign_path(&mut {}, &[{}], {});",
                root, steps.join(", "), rhs
            ));
        }
        Stmt::Return(expr) => {
            let rhs = emit_expr(expr, cx)?;
            indent(out, depth, &format!("return {};", rhs));
        }
        Stmt::ExprStmt(expr) => {
            let rendered = emit_expr(expr, cx)?;
            indent(out, depth, &format!("let _ = {};", rendered));
        }
        Stmt::FnDef { name, params, body, .. } => {
            let param_list: String = params.iter()
                .map(|(p, _)| format!("mut {}: V", ident(p)))
                .collect::<Vec<_>>()
                .join(", ");
            indent(out, depth, &format!("pub fn {}({}) -> V {{", ident(name), param_list));
            for s in body {
                emit_stmt(out, s, depth + 1, deps, cx)?;
            }
            indent(out, depth + 1, "V::Void");
            indent(out, depth, "}");
        }
        Stmt::While(cond, body) => {
            let c = emit_expr(cond, cx)?;
            indent(out, depth, &format!("while v_truthy(&{}) {{", c));
            for s in body {
                emit_stmt(out, s, depth + 1, deps, cx)?;
            }
            indent(out, depth, "}");
        }
        Stmt::IfElse(cond, then_body, else_body) => {
            let c = emit_expr(cond, cx)?;
            indent(out, depth, &format!("if v_truthy(&{}) {{", c));
            for s in then_body {
                emit_stmt(out, s, depth + 1, deps, cx)?;
            }
            if let Some(els) = else_body {
                indent(out, depth, "} else {");
                for s in els {
                    emit_stmt(out, s, depth + 1, deps, cx)?;
                }
            }
            indent(out, depth, "}");
        }
        Stmt::ForLoop(var, iter_expr, body) => {
            let iter_s = emit_expr(iter_expr, cx)?;
            indent(out, depth, &format!("for {} in v_iter(&{}) {{", ident(var), iter_s));
            for s in body {
                emit_stmt(out, s, depth + 1, deps, cx)?;
            }
            indent(out, depth, "}");
        }
        Stmt::Use(segments, wildcard) => {
            let Some(root) = segments.first() else { return Ok(()); };
            if is_builtin_use(root) { return Ok(()); }
            if root == "crate" && segments.len() >= 2 {
                let path: Vec<String> = segments.iter().skip(1).map(|s| ident(s)).collect();
                if *wildcard {
                    indent(out, depth, &format!("use {}::*;", path.join("::")));
                } else {
                    indent(out, depth, &format!("use {};", path.join("::")));
                }
                return Ok(());
            }
            deps.push(Dependency { segments: segments.clone(), wildcard: *wildcard });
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
            let v = emit_expr(value, cx)?;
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
        Stmt::TraitDef { .. } | Stmt::ImplBlock { .. } => {}
        Stmt::StructDef { name, fields } => {
            let entries: Vec<String> = fields.iter()
                .map(|(f, _)| format!("({:?}.into(), V::Void)", f))
                .collect();
            indent(out, depth, &format!(
                "let mut {} = V::Struct(vec![{}].into_iter().collect());",
                ident(name), entries.join(", ")
            ));
        }
    }
    Ok(())
}

/// walks a Field/Index lvalue chain into a root identifier plus emitted Step nodes.
fn collect_lvalue_path(expr: &Expr, steps: &mut Vec<String>, cx: &Ctx) -> Result<String, String> {
    match expr {
        Expr::Ident(name) => Ok(ident(name)),
        Expr::Field(inner, field) => {
            let root = collect_lvalue_path(inner, steps, cx)?;
            steps.push(format!("Step::Field({:?}.into())", field));
            Ok(root)
        }
        Expr::Index(inner, idx) => {
            let root = collect_lvalue_path(inner, steps, cx)?;
            let i = emit_expr(idx, cx)?;
            steps.push(format!("Step::Index(v_num(&{}) as i64)", i));
            Ok(root)
        }
        _ => Err("assignment target must root at a variable".into()),
    }
}

/// builtin names lowered to a single runtime dispatch call.
const VALUE_BUILTINS: &[&str] = &[
    "sin", "cos", "tan", "asin", "acos", "atan", "sqrt", "cbrt", "abs", "ln", "log",
    "atan2", "hypot", "pow", "copysign", "fmod",
    "floor", "ceil", "round", "rand", "seed",
    "sum", "avg", "min", "max", "count", "std_devp", "std_devs",
    "len", "range", "push",
    "take", "skip", "drop", "chunk", "window", "zip", "flatten", "distinct", "unique", "delta",
    "sort", "hooks", "module_paths", "module_subpaths",
    "ring", "peek", "history",
];

/// maps a higher-order builtin name to the runtime function, None when not higher-order.
fn hof_vname(lname: &str) -> Option<&'static str> {
    Some(match lname {
        "map" => "v_map",
        "each" => "v_each",
        "filter" => "v_filter",
        "find" => "v_find",
        "all" => "v_all",
        "any" => "v_any",
        "take_while" => "v_take_while",
        "skip_while" => "v_skip_while",
        "inspect" | "tap" => "v_inspect",
        "flat_map" => "v_flat_map",
        "sort_by" => "v_sort_by",
        "reduce" => "v_reduce",
        "fold" => "v_fold",
        "scan" => "v_scan",
        _ => return None,
    })
}

/// true for the higher-order builtins taking a two-argument accumulator function.
fn hof_is_binary(lname: &str) -> bool { matches!(lname, "fold" | "reduce" | "scan") }

/// resolves a higher-order function argument, wrapping builtins in a closure and passing user functions directly.
fn hof_fn_arg(name: &str, binary: bool, cx: &Ctx) -> String {
    if cx.user_fns.contains(name) {
        return ident(name);
    }
    let lname = name.to_ascii_lowercase();
    if VALUE_BUILTINS.contains(&lname.as_str()) {
        return if binary {
            format!("(|__a: V, __b: V| v_builtin_call({:?}, &[__a, __b]).unwrap_or(V::Void))", lname)
        } else {
            format!("(|__v: V| v_builtin_call({:?}, &[__v]).unwrap_or(V::Void))", lname)
        };
    }
    ident(name)
}

/// emits a higher-order call, first value arg by reference, function argument last.
fn emit_hof_core(vname: &str, val_args: &[Expr], fn_arg: &str, cx: &Ctx) -> Result<String, String> {
    let mut parts = Vec::with_capacity(val_args.len() + 1);
    for (i, a) in val_args.iter().enumerate() {
        let s = emit_expr(a, cx)?;
        parts.push(if i == 0 { format!("&{}", s) } else { s });
    }
    parts.push(fn_arg.to_string());
    Ok(format!("{}({})", vname, parts.join(", ")))
}

/// lowers a free-call higher-order builtin to the runtime function.
fn try_hof_call(lname: &str, args: &[Expr], cx: &Ctx) -> Result<Option<String>, String> {
    // ring iter takes the function as the middle of three arguments.
    if lname == "iter" && args.len() == 3 {
        let Expr::Ident(fname) = &args[1] else {
            return Err("iter() expects a function name as its second argument".into());
        };
        let arr = emit_expr(&args[0], cx)?;
        let ring = emit_expr(&args[2], cx)?;
        return Ok(Some(format!("v_ring_iter(&{}, {}, &{})", arr, hof_fn_arg(fname, false, cx), ring)));
    }
    let Some(vname) = hof_vname(lname) else { return Ok(None); };
    let Some((fn_arg, val_args)) = args.split_last() else {
        return Err(format!("{}() requires arguments", lname));
    };
    let Expr::Ident(fname) = fn_arg else {
        return Err(format!("{}() expects a function name as its last argument", lname));
    };
    let resolved = hof_fn_arg(fname, hof_is_binary(lname), cx);
    Ok(Some(emit_hof_core(vname, val_args, &resolved, cx)?))
}

/// lowers a method-call higher-order builtin only when the trailing argument names a user function.
fn try_hof_method(lname: &str, recv: &Expr, args: &[Expr], cx: &Ctx) -> Result<Option<String>, String> {
    let Some(vname) = hof_vname(lname) else { return Ok(None); };
    let Some((fn_arg, mid)) = args.split_last() else { return Ok(None); };
    let Expr::Ident(fname) = fn_arg else { return Ok(None); };
    if !cx.user_fns.contains(fname) { return Ok(None); }
    let mut val_args = vec![recv.clone()];
    val_args.extend(mid.iter().cloned());
    let resolved = hof_fn_arg(fname, hof_is_binary(lname), cx);
    Ok(Some(emit_hof_core(vname, &val_args, &resolved, cx)?))
}

fn emit_expr(expr: &Expr, cx: &Ctx) -> Result<String, String> {
    if let Some(custom) = cx.hook.expr(expr) {
        return Ok(custom);
    }
    Ok(match expr {
        Expr::Num(n) => format!("V::Num({})", fmt_num(*n)),
        Expr::ComplexPair(l, r) => {
            if cx.dashu {
                format!("make_complex_v({}, {})", emit_expr(l, cx)?, emit_expr(r, cx)?)
            } else {
                return Err("`;` builds a complex number — add `use dashu` (or `use complex`)".into());
            }
        }
        Expr::BigInt(i) => {
            if cx.dashu {
                format!("V::Big(Num::Int(IBig::from_str({:?}).unwrap()))", i.to_string())
            } else {
                return Err("big-integer literals require `use dashu`".into());
            }
        }
        Expr::Spice(n, unit) => format!("V::Spice({}, {:?}.into())", fmt_num(*n), unit),
        Expr::Bool(b) => format!("V::Bool({})", b),
        Expr::Str(s) => format!("V::Str({:?}.into())", s),
        Expr::Ident(name) if name == "pi" => "V::Num(std::f64::consts::PI)".to_string(),
        Expr::Ident(name) if name == "e" => "V::Num(std::f64::consts::E)".to_string(),
        Expr::Ident(name) => format!("{}.clone()", ident(name)),
        Expr::UnaryOp(op, inner) => {
            let inner_s = emit_expr(inner, cx)?;
            match op {
                Op::Neg => format!("v_neg(&{})", inner_s),
                Op::Not => format!("v_not(&{})", inner_s),
                Op::Strip => format!("v_strip(&{})", inner_s),
                _ => format!("v_neg(&{})", inner_s),
            }
        }
        Expr::BinOp(op, l, r) => {
            let ls = emit_expr(l, cx)?;
            let rs = emit_expr(r, cx)?;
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
            if let Some(custom) = cx.hook.call(name, args) {
                custom
            } else if cx.user_fns.contains(name) {
                // user function shadows the same-named builtin.
                let arg_list = emit_args(args, cx)?;
                format!("{}({})", ident(name), arg_list.join(", "))
            } else {
                let lname = name.to_ascii_lowercase();
                if let Some(s) = try_hof_call(&lname, args, cx)? {
                    s
                } else if VALUE_BUILTINS.contains(&lname.as_str()) {
                    let arg_list = emit_args(args, cx)?;
                    format!("v_builtin_call({:?}, &[{}]).unwrap_or(V::Void)", lname, arg_list.join(", "))
                } else if matches!(lname.as_str(), "big" | "rational" | "real" | "complex") {
                    if !cx.dashu {
                        return Err(format!(
                            "{}() requires `use dashu` (or `use bignum` / `use complex`)",
                            name
                        ));
                    }
                    match lname.as_str() {
                        "big" if args.len() == 1 => format!("v_big(&{})", emit_expr(&args[0], cx)?),
                        "real" if args.len() == 1 => format!("v_real(&{})", emit_expr(&args[0], cx)?),
                        "rational" if args.len() == 2 => format!(
                            "v_rational(&{}, &{})",
                            emit_expr(&args[0], cx)?,
                            emit_expr(&args[1], cx)?
                        ),
                        "complex" if args.len() == 2 => format!(
                            "make_complex_v({}, {})",
                            emit_expr(&args[0], cx)?,
                            emit_expr(&args[1], cx)?
                        ),
                        _ => return Err(format!("{}() called with the wrong number of arguments", name)),
                    }
                } else {
                    let arg_list = emit_args(args, cx)?;
                    format!("{}({})", ident(name), arg_list.join(", "))
                }
            }
        }
        Expr::Array(items) => {
            let parts: Vec<String> = items.iter()
                .map(|e| emit_expr(e, cx))
                .collect::<Result<_, _>>()?;
            format!("V::Array(vec![{}])", parts.join(", "))
        }
        Expr::Index(base, idx) => {
            let b = emit_expr(base, cx)?;
            let i = emit_expr(idx, cx)?;
            format!("v_index(&{}, &{})", b, i)
        }
        Expr::Range(start, end) => {
            let s = emit_expr(start, cx)?;
            let e = emit_expr(end, cx)?;
            format!("v_range(&{}, &{})", s, e)
        }
        Expr::IsCheck(inner, type_name) => {
            let i = emit_expr(inner, cx)?;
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
                    let val = emit_expr(v, cx)?;
                    Ok(format!("({:?}.into(), {})", k, val))
                })
                .collect::<Result<Vec<_>, String>>()?;
            format!("V::Struct(vec![{}].into_iter().collect())", entries.join(", "))
        }
        Expr::Field(base, field) => {
            let b = emit_expr(base, cx)?;
            format!("v_field(&{}, {:?})", b, field)
        }
        Expr::MethodCall(recv, method, args) => {
            let lname = method.to_ascii_lowercase();
            // method-call higher-order builtins.
            if let Some(s) = try_hof_method(&lname, recv, args, cx)? {
                s
            } else {
                let r = emit_expr(recv, cx)?;
                let arg_list = emit_args(args, cx)?;
                if arg_list.is_empty() {
                    format!("v_method_call(&{}, {:?}, &[])", r, method)
                } else {
                    format!("v_method_call(&{}, {:?}, &[{}])", r, method, arg_list.join(", "))
                }
            }
        }
        Expr::StaticCall(type_name, method, args) => {
            let arg_list = emit_args(args, cx)?;
            format!("{}__{}({})", ident(type_name), ident(method), arg_list.join(", "))
        }
        Expr::Qualified(base, segment) => {
            return Err(format!(
                "qualified path '{}::{}' needs a DecomposeHook to lower it",
                base, segment
            ));
        }
        Expr::Path { segments, .. } => {
            return Err(format!(
                "path expression '{}' needs a DecomposeHook to lower it",
                segments.join("::")
            ));
        }
    })
}

/// emits each argument expression.
fn emit_args(args: &[Expr], cx: &Ctx) -> Result<Vec<String>, String> {
    args.iter().map(|a| emit_expr(a, cx)).collect()
}

/// recognizes spice and ring as language directives rather than resolvable modules.
fn is_builtin_use(root: &str) -> bool {
    matches!(root, "spice" | "ring" | "dashu" | "bignum" | "complex")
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
use std::rc::Rc;
use std::cell::RefCell;

#[derive(Clone, Debug, PartialEq)]
pub enum V {
    Num(f64),
    Str(String),
    Bool(bool),
    Array(Vec<V>),
    Struct(BTreeMap<String, V>),
    /// scalar carrying a SPICE unit.
    Spice(f64, String),
    /// shared fixed-capacity ring buffer.
    Ring(Rc<RefCell<RingBuf>>),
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
            V::Spice(n, u) => write!(f, "{}", format_spice(*n, u)),
            V::Ring(r) => write!(f, "{}", r.borrow().display()),
            V::Void => write!(f, "()"),
        }
    }
}

/// shared mutable ring buffer with FIFO eviction.
#[derive(Debug, PartialEq)]
pub struct RingBuf {
    pub volume: usize,
    pub shape: Option<(usize, usize)>,
    pub slots: Vec<Option<V>>,
    pub head: usize,
    pub len: usize,
}

impl RingBuf {
    pub fn flat(volume: usize) -> Self {
        RingBuf { volume, shape: None, slots: vec![None; volume], head: 0, len: 0 }
    }
    pub fn rect(length: usize, width: usize) -> Self {
        let v = length.saturating_mul(width);
        RingBuf { volume: v, shape: Some((length, width)), slots: vec![None; v], head: 0, len: 0 }
    }
    /// pushes a run, overwriting oldest entries once full.
    pub fn push_run(&mut self, incoming: &[V]) {
        if self.volume == 0 { return; }
        for v in incoming {
            self.slots[self.head] = Some(v.clone());
            self.head = (self.head + 1) % self.volume;
            if self.len < self.volume { self.len += 1; }
        }
    }
    /// cloned chronological snapshot of filled slots.
    pub fn snapshot(&self) -> Vec<V> {
        if self.len == 0 { return Vec::new(); }
        let start = (self.head + self.volume - self.len) % self.volume;
        (0..self.len).map(|i| self.slots[(start + i) % self.volume].clone().unwrap()).collect()
    }
    pub fn display(&self) -> String {
        let parts: Vec<String> = self.snapshot().into_iter().map(|v| match v {
            V::Str(s) => format!("\"{}\"", s),
            V::Void => "null".to_string(),
            other => format!("{}", other),
        }).collect();
        let shape = match self.shape {
            Some((l, w)) => format!(" [{}x{}]", l, w),
            None => String::new(),
        };
        format!("ring{}({})", shape, parts.join(", "))
    }
}

enum Step { Field(String), Index(i64) }
"#;

const PRELUDE_FNS: &str = r#"fn v_num(v: &V) -> f64 { match v { V::Num(n) => *n, V::Spice(n, _) => *n, V::Bool(b) => if *b { 1.0 } else { 0.0 }, _ => 0.0 } }
fn v_truthy(v: &V) -> bool { match v { V::Bool(b) => *b, V::Num(n) => *n != 0.0, V::Spice(n, _) => *n != 0.0, V::Str(s) => !s.is_empty(), V::Array(a) => !a.is_empty(), V::Struct(m) => !m.is_empty(), V::Ring(r) => r.borrow().len > 0, _ => false } }
fn v_is_spice(v: &V) -> bool { matches!(v, V::Spice(_, _)) }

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

fn v_add(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("add", a, b) { return r; } match (a, b) { (V::Str(s1), V::Str(s2)) => V::Str(format!("{}{}", s1, s2)), (V::Str(s), o) => V::Str(format!("{}{}", s, o)), (o, V::Str(s)) => V::Str(format!("{}{}", o, s)), (V::Array(a1), V::Array(a2)) => V::Array([a1.as_slice(), a2.as_slice()].concat()), (V::Array(a1), o) => { let mut v = a1.clone(); v.push(o.clone()); V::Array(v) }, (o, V::Array(a2)) => { let mut v = vec![o.clone()]; v.extend(a2.iter().cloned()); V::Array(v) }, _ => v_spice_arith("add", a, b) } }
fn v_sub(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("sub", a, b) { return r; } v_spice_arith("sub", a, b) }
fn v_mul(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("mul", a, b) { return r; } v_spice_arith("mul", a, b) }
fn v_div(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("div", a, b) { return r; } v_spice_arith("div", a, b) }
fn v_rem(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("rem", a, b) { return r; } v_spice_arith("rem", a, b) }
fn v_pow(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("pow", a, b) { return r; } v_spice_arith("pow", a, b) }

fn v_eq(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("eq", a, b) { return r; } if v_is_spice(a) || v_is_spice(b) { return V::Bool(v_num(a) == v_num(b)); } V::Bool(a == b) }
fn v_neq(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("ne", a, b) { return r; } if v_is_spice(a) || v_is_spice(b) { return V::Bool(v_num(a) != v_num(b)); } V::Bool(a != b) }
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
    let mut full = vec![recv.clone()];
    full.extend_from_slice(args);
    if let Some(t) = v_struct_type(recv) {
        if let Some(r) = v_dispatch(&t, method, &full) { return r; }
    }
    // non-struct method calls fall back to the free-call builtins.
    if let Some(r) = v_builtin_call(method, &full) { return r; }
    V::Void
}
fn v_arg(a: &[V], i: usize) -> V { a.get(i).cloned().unwrap_or(V::Void) }
fn v_scalar_of(v: &V) -> f64 { match v { V::Num(n) => *n, V::Array(a) if a.len() == 2 => match &a[0] { V::Num(n) => *n, _ => 0.0 }, _ => 0.0 } }
fn v_vals_equal(a: &V, b: &V) -> bool { match (a, b) { (V::Num(x), V::Num(y)) => x == y, (V::Bool(x), V::Bool(y)) => x == y, (V::Str(x), V::Str(y)) => x == y, _ => false } }
fn v_flatten_nums(v: &V, out: &mut Vec<f64>) { match v { V::Num(n) => out.push(*n), V::Array(items) => { for it in items { v_flatten_nums(it, out); } }, V::Str(s) => { if let Ok(n) = s.trim().parse::<f64>() { out.push(n); } }, _ => {} } }
fn v_sort_vals(items: &mut Vec<V>) { let all_num = items.iter().all(|v| matches!(v, V::Num(_)) || matches!(v, V::Array(a) if a.len() == 2 && matches!(&a[0], V::Num(_)))); if all_num { items.sort_by(|a, b| v_scalar_of(a).partial_cmp(&v_scalar_of(b)).unwrap_or(std::cmp::Ordering::Equal)); } else { items.sort_by(|a, b| format!("{}", a).cmp(&format!("{}", b))); } }
fn v_aggregate(name: &str, nums: &[f64]) -> V { match name { "sum" => V::Num(nums.iter().sum()), "count" => V::Num(nums.len() as f64), "avg" => if nums.is_empty() { V::Void } else { V::Num(nums.iter().sum::<f64>() / nums.len() as f64) }, "min" => nums.iter().copied().fold(None, |acc, n| Some(match acc { Some(a) => f64::min(a, n), None => n })).map(V::Num).unwrap_or(V::Void), "max" => nums.iter().copied().fold(None, |acc, n| Some(match acc { Some(a) => f64::max(a, n), None => n })).map(V::Num).unwrap_or(V::Void), "std_devp" | "std_devs" => { let n = nums.len(); if n == 0 || (name == "std_devs" && n < 2) { return V::Void; } let mean = nums.iter().sum::<f64>() / n as f64; let ss: f64 = nums.iter().map(|v| (v - mean).powi(2)).sum(); let div = if name == "std_devp" { n as f64 } else { (n - 1) as f64 }; V::Num((ss / div).sqrt()) }, _ => V::Void } }
fn v_chunk(v: &V, n: usize) -> V { if n == 0 { return V::Void; } match v { V::Array(a) => V::Array(a.chunks(n).map(|c| V::Array(c.to_vec())).collect()), _ => V::Void } }
fn v_window(v: &V, n: usize) -> V { if n == 0 { return V::Void; } match v { V::Array(a) => { if a.len() < n { return V::Array(vec![]); } V::Array((0..=a.len() - n).map(|i| V::Array(a[i..i + n].to_vec())).collect()) }, _ => V::Void } }
fn v_zip_vals(l: &V, r: &V) -> V { match (l, r) { (V::Array(x), V::Array(y)) => V::Array(x.iter().enumerate().map(|(i, e)| V::Array(vec![e.clone(), y.get(i).cloned().unwrap_or(V::Void)])).collect()), _ => V::Void } }
fn v_flatten_vals(v: &V) -> V { match v { V::Array(a) => { let mut out = Vec::new(); for e in a { match e { V::Array(inner) => out.extend(inner.clone()), o => out.push(o.clone()) } } V::Array(out) }, _ => V::Void } }
fn v_distinct(v: &V) -> V { match v { V::Array(a) => { let mut out: Vec<V> = Vec::new(); for e in a { if !out.iter().any(|s| v_vals_equal(s, e)) { out.push(e.clone()); } } V::Array(out) }, _ => V::Void } }
fn v_delta(v: &V) -> V { match v { V::Array(a) => { let nums: Vec<f64> = a.iter().map(v_scalar_of).collect(); V::Array(nums.windows(2).map(|w| V::Num(w[1] - w[0])).collect()) }, _ => V::Void } }
fn v_rng_state(set: Option<u64>) -> u64 { use std::cell::Cell; thread_local!(static S: Cell<u64> = Cell::new({ use std::time::{SystemTime, UNIX_EPOCH}; let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x9E3779B97F4A7C15); nanos.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xDEADBEEFCAFEBABE })); S.with(|c| { if let Some(v) = set { c.set(if v == 0 { 0x9E3779B97F4A7C15 } else { v }); return 0; } let mut x = c.get(); if x == 0 { x = 0x9E3779B97F4A7C15; } x ^= x >> 12; x ^= x << 25; x ^= x >> 27; c.set(x); x.wrapping_mul(0x2545F4914F6CDD1D) }) }
fn v_rng_unit() -> f64 { (v_rng_state(None) >> 11) as f64 / (1u64 << 53) as f64 }
fn v_rand(a: &[V]) -> V { match a.len() { 0 => V::Num(v_rng_unit()), 1 => match v_arg(a, 0) { V::Num(n) => { if n <= 0.0 { V::Void } else { V::Num((v_rng_unit() * n).floor()) } }, V::Array(x) => { if x.is_empty() { V::Void } else { let i = (v_rng_unit() * x.len() as f64) as usize; x[i.min(x.len() - 1)].clone() } }, _ => V::Void }, _ => { let lo = v_num(&v_arg(a, 0)); let hi = v_num(&v_arg(a, 1)); if hi <= lo { V::Void } else { V::Num(lo + v_rng_unit() * (hi - lo)) } } } }
fn v_map(a: &V, f: fn(V) -> V) -> V { match a { V::Array(x) => V::Array(x.iter().cloned().map(f).collect()), _ => V::Void } }
fn v_each(a: &V, f: fn(V) -> V) -> V { if let V::Array(x) = a { for v in x { f(v.clone()); } } V::Void }
fn v_filter(a: &V, f: fn(V) -> V) -> V { match a { V::Array(x) => V::Array(x.iter().filter(|v| v_truthy(&f((*v).clone()))).cloned().collect()), _ => V::Void } }
fn v_find(a: &V, f: fn(V) -> V) -> V { if let V::Array(x) = a { for v in x { if v_truthy(&f(v.clone())) { return v.clone(); } } } V::Void }
fn v_all(a: &V, f: fn(V) -> V) -> V { if let V::Array(x) = a { for v in x { if !v_truthy(&f(v.clone())) { return V::Bool(false); } } } V::Bool(true) }
fn v_any(a: &V, f: fn(V) -> V) -> V { if let V::Array(x) = a { for v in x { if v_truthy(&f(v.clone())) { return V::Bool(true); } } } V::Bool(false) }
fn v_take_while(a: &V, f: fn(V) -> V) -> V { let mut out = Vec::new(); if let V::Array(x) = a { for v in x { if !v_truthy(&f(v.clone())) { break; } out.push(v.clone()); } } V::Array(out) }
fn v_skip_while(a: &V, f: fn(V) -> V) -> V { let mut out = Vec::new(); let mut dropping = true; if let V::Array(x) = a { for v in x { if dropping { if v_truthy(&f(v.clone())) { continue; } dropping = false; } out.push(v.clone()); } } V::Array(out) }
fn v_inspect(a: &V, f: fn(V) -> V) -> V { if let V::Array(x) = a { for v in x { f(v.clone()); } } a.clone() }
fn v_flat_map(a: &V, f: fn(V) -> V) -> V { let mut out = Vec::new(); if let V::Array(x) = a { for v in x { match f(v.clone()) { V::Array(inner) => out.extend(inner), V::Void => {}, o => out.push(o) } } } V::Array(out) }
fn v_sort_by(a: &V, f: fn(V) -> V) -> V { match a { V::Array(x) => { let mut keyed: Vec<(V, V)> = x.iter().map(|v| (f(v.clone()), v.clone())).collect(); let mut keys: Vec<V> = keyed.iter().map(|(k, _)| k.clone()).collect(); v_sort_vals(&mut keys); let mut out = Vec::new(); for k in keys { if let Some(p) = keyed.iter().position(|(kk, _)| v_vals_equal(kk, &k)) { out.push(keyed.remove(p).1); } } V::Array(out) }, _ => V::Void } }
fn v_reduce(a: &V, f: fn(V, V) -> V) -> V { match a { V::Array(x) => { let mut it = x.iter().cloned(); let mut acc = match it.next() { Some(v) => v, None => return V::Void }; for v in it { acc = f(acc, v); } acc }, _ => V::Void } }
fn v_fold(a: &V, seed: V, f: fn(V, V) -> V) -> V { let mut acc = seed; if let V::Array(x) = a { for v in x { acc = f(acc, v.clone()); } } acc }
fn v_scan(a: &V, seed: V, f: fn(V, V) -> V) -> V { let mut acc = seed; let mut out = Vec::new(); if let V::Array(x) = a { for v in x { acc = f(acc, v.clone()); out.push(acc.clone()); } } V::Array(out) }
fn v_unwrap_spice(v: &V) -> (f64, Option<String>) { match v { V::Spice(n, u) => (*n, Some(u.clone())), _ => (v_num(v), None) } }
fn v_retag_spice(n: f64, unit: Option<String>) -> V { match unit { Some(u) => V::Spice(n, u), None => V::Num(n) } }
fn v_unit_mul(a: &str, b: &str) -> Option<String> { match (a.is_empty(), b.is_empty()) { (true, true) => None, (true, false) => Some(b.to_string()), (false, true) => Some(a.to_string()), (false, false) if a == b => Some(format!("{}\u{b2}", a)), (false, false) => Some(format!("{}\u{b7}{}", a, b)) } }
fn v_unit_div(a: &str, b: &str) -> Option<String> { if a == b { return None; } if b.is_empty() { return if a.is_empty() { None } else { Some(a.to_string()) }; } if a.is_empty() { return Some(format!("1/{}", b)); } Some(format!("{}/{}", a, b)) }
fn v_unit_pow(a: &str, exp: f64) -> Option<String> { if a.is_empty() { return None; } if exp == 1.0 { return Some(a.to_string()); } if exp == 2.0 { return Some(format!("{}\u{b2}", a)); } if exp == 3.0 { return Some(format!("{}\u{b3}", a)); } if exp == 0.5 { return Some(format!("\u{221a}{}", a)); } if exp == exp.trunc() && exp.abs() < 1e9 { return Some(format!("{}^{}", a, exp as i64)); } Some(format!("{}^{}", a, exp)) }
fn v_unit_additive(a: &str, b: &str) -> Option<String> { if a == b { if a.is_empty() { None } else { Some(a.to_string()) } } else if a.is_empty() { Some(b.to_string()) } else if b.is_empty() { Some(a.to_string()) } else { None } }
fn v_spice_arith(op: &str, a: &V, b: &V) -> V {
    let (an, au) = v_unwrap_spice(a);
    let (bn, bu) = v_unwrap_spice(b);
    let had = au.is_some() || bu.is_some();
    let la = au.unwrap_or_default();
    let ra = bu.unwrap_or_default();
    let unit_after = if !had { None } else { match op {
        "add" | "sub" | "rem" => v_unit_additive(&la, &ra),
        "mul" => v_unit_mul(&la, &ra),
        "div" => v_unit_div(&la, &ra),
        "pow" => v_unit_pow(&la, bn),
        _ => None,
    } };
    let res = match op { "add" => an + bn, "sub" => an - bn, "mul" => an * bn, "div" => if bn == 0.0 { f64::NAN } else { an / bn }, "rem" => an % bn, "pow" => an.powf(bn), _ => 0.0 };
    v_retag_spice(res, unit_after)
}
fn format_spice(n: f64, unit: &str) -> String {
    if n == 0.0 { return format!("0{}", unit); }
    if !n.is_finite() { return format!("{}{}", n, unit); }
    let abs_n = n.abs();
    let (prefix, scale): (&str, f64) = if abs_n >= 1.0 { ("", 1.0) } else if abs_n >= 1e-3 { ("m", 1e-3) } else if abs_n >= 1e-6 { ("U", 1e-6) } else if abs_n >= 1e-9 { ("N", 1e-9) } else { ("p", 1e-12) };
    let mantissa = n / scale;
    let mag = mantissa.abs().log10().floor() as i32;
    let decimals = (2 - mag).max(0) as usize;
    let raw = format!("{:.*}", decimals, mantissa);
    let trimmed: &str = if raw.contains('.') { raw.trim_end_matches('0').trim_end_matches('.') } else { raw.as_str() };
    let compound = unit.chars().any(|c| !c.is_ascii_alphabetic());
    let sep = if compound && !unit.is_empty() { " " } else { "" };
    format!("{}{}{}{}", trimmed, prefix, sep, unit)
}
fn v_ring_new(a: &[V]) -> V {
    match a.len() {
        1 => match v_arg(a, 0) {
            V::Num(n) if n >= 0.0 && n.is_finite() && n == n.trunc() => V::Ring(Rc::new(RefCell::new(RingBuf::flat(n as usize)))),
            V::Array(items) if items.len() == 2 => { let l = v_num(&items[0]).max(0.0) as usize; let w = v_num(&items[1]).max(0.0) as usize; V::Ring(Rc::new(RefCell::new(RingBuf::rect(l, w)))) }
            _ => V::Void,
        },
        2 => match (v_arg(a, 0), v_arg(a, 1)) { (V::Bool(false), V::Num(n)) if n >= 0.0 && n.is_finite() && n == n.trunc() => V::Ring(Rc::new(RefCell::new(RingBuf::flat(n as usize)))), _ => V::Void },
        _ => V::Void,
    }
}
fn v_ring_peek(a: &[V]) -> V {
    let r = match v_arg(a, 0) { V::Ring(r) => r, _ => return V::Void };
    let snapshot = r.borrow().snapshot();
    if a.len() >= 2 { let n = v_num(&v_arg(a, 1)).max(0.0) as usize; let take = n.min(snapshot.len()); V::Array(snapshot[snapshot.len() - take..].to_vec()) } else { V::Array(snapshot) }
}
fn v_ring_iter(arr: &V, f: fn(V) -> V, ring: &V) -> V {
    let r = match ring { V::Ring(r) => r.clone(), _ => return V::Void };
    if let V::Array(items) = arr {
        for v in items {
            let pushed = match f(v.clone()) { V::Array(a) => a, V::Void => Vec::new(), other => vec![other] };
            r.borrow_mut().push_run(&pushed);
        }
    }
    V::Ring(r)
}
fn v_builtin_call(name: &str, a: &[V]) -> Option<V> {
    let r = match name {
        "sin" => V::Num(v_num(&v_arg(a, 0)).sin()),
        "cos" => V::Num(v_num(&v_arg(a, 0)).cos()),
        "tan" => V::Num(v_num(&v_arg(a, 0)).tan()),
        "asin" => V::Num(v_num(&v_arg(a, 0)).asin()),
        "acos" => V::Num(v_num(&v_arg(a, 0)).acos()),
        "atan" => V::Num(v_num(&v_arg(a, 0)).atan()),
        "atan2" => V::Num(v_num(&v_arg(a, 0)).atan2(v_num(&v_arg(a, 1)))),
        "hypot" => V::Num(v_num(&v_arg(a, 0)).hypot(v_num(&v_arg(a, 1)))),
        "pow" => { let x = v_num(&v_arg(a, 0)); let y = if a.len() >= 2 { v_num(&v_arg(a, 1)) } else { 2.0 }; V::Num(x.powf(y)) }
        "copysign" => { let x = v_num(&v_arg(a, 0)); let y = if a.len() >= 2 { v_num(&v_arg(a, 1)) } else { 1.0 }; V::Num(x.copysign(y)) }
        "fmod" => { let x = v_num(&v_arg(a, 0)); let y = if a.len() >= 2 { v_num(&v_arg(a, 1)) } else { 1.0 }; V::Num(x % y) }
        "sqrt" => V::Num(v_num(&v_arg(a, 0)).sqrt()),
        "cbrt" => V::Num(v_num(&v_arg(a, 0)).cbrt()),
        "abs" => V::Num(v_num(&v_arg(a, 0)).abs()),
        "ln" => V::Num(v_num(&v_arg(a, 0)).ln()),
        "log" => { let x = v_num(&v_arg(a, 0)); V::Num(if a.len() >= 2 { x.log(v_num(&v_arg(a, 1))) } else { x.log10() }) }
        "floor" | "ceil" | "round" => { let n = v_num(&v_arg(a, 0)); let digits = if a.len() >= 2 { v_num(&v_arg(a, 1)) as i32 } else { 0 }; let f = 10f64.powi(digits); let s = n * f; V::Num(match name { "floor" => s.floor() / f, "ceil" => s.ceil() / f, _ => s.round() / f }) }
        "rand" => v_rand(a),
        "seed" => { v_rng_state(Some(v_num(&v_arg(a, 0)).to_bits())); V::Void }
        "sum" | "avg" | "min" | "max" | "count" | "std_devp" | "std_devs" => { let mut nums = Vec::new(); v_flatten_nums(&v_arg(a, 0), &mut nums); v_aggregate(name, &nums) }
        "len" => match v_arg(a, 0) { V::Str(s) => V::Num(s.len() as f64), V::Array(x) => V::Num(x.len() as f64), _ => V::Void },
        "range" => { let s = v_num(&v_arg(a, 0)) as i64; let e = v_num(&v_arg(a, 1)) as i64; V::Array((s..e).map(|n| V::Num(n as f64)).collect()) }
        "push" => match v_arg(a, 0) { V::Array(mut x) => { x.push(v_arg(a, 1)); V::Array(x) }, _ => V::Void },
        "take" => match v_arg(a, 0) { V::Array(x) => V::Array(x.into_iter().take(v_num(&v_arg(a, 1)).max(0.0) as usize).collect()), _ => V::Void },
        "skip" | "drop" => match v_arg(a, 0) { V::Array(x) => V::Array(x.into_iter().skip(v_num(&v_arg(a, 1)).max(0.0) as usize).collect()), _ => V::Void },
        "chunk" => v_chunk(&v_arg(a, 0), v_num(&v_arg(a, 1)).max(0.0) as usize),
        "window" => v_window(&v_arg(a, 0), v_num(&v_arg(a, 1)).max(0.0) as usize),
        "zip" => v_zip_vals(&v_arg(a, 0), &v_arg(a, 1)),
        "flatten" => v_flatten_vals(&v_arg(a, 0)),
        "distinct" | "unique" => v_distinct(&v_arg(a, 0)),
        "delta" => v_delta(&v_arg(a, 0)),
        "sort" => { let mut x = match v_arg(a, 0) { V::Array(x) => x, _ => return Some(V::Void) }; v_sort_vals(&mut x); V::Array(x) }
        "ring" => v_ring_new(a),
        "peek" | "history" => v_ring_peek(a),
        "hooks" | "module_paths" | "module_subpaths" => V::Array(vec![]),
        _ => return None,
    };
    Some(r)
}
"#;

const DASHU_TOWER: &str = r#"
use dashu::integer::{IBig, UBig};
use dashu::rational::RBig;
use dashu::float::DBig;
use dashu::complex::CBig;
use dashu::float::round::mode::HalfAway;
use std::str::FromStr;

type Cplx = CBig<HalfAway, 10>;

#[derive(Clone, Debug, PartialEq)]
pub enum Num { Int(IBig), Ratio(RBig), Real(DBig), Complex(Box<V>, Box<V>) }

fn num_prec() -> usize { 128 }
fn num_display(n: &Num) -> String { match n { Num::Int(i) => i.to_string(), Num::Ratio(r) => r.to_string(), Num::Real(f) => f.to_string(), Num::Complex(re, im) => complex_display(re, im) } }
fn num_to_f64(n: &Num) -> f64 { match n { Num::Int(i) => i.to_f64().value(), Num::Ratio(r) => r.to_f64().value(), Num::Real(f) => f.to_f64().value(), Num::Complex(re, _) => value_to_dbig(re).to_f64().value() } }
fn num_is_zero(n: &Num) -> bool { match n { Num::Int(i) => i == &IBig::ZERO, Num::Ratio(r) => r == &RBig::ZERO, Num::Real(f) => f == &DBig::ZERO, Num::Complex(re, im) => v_is_zero_val(re) && v_is_zero_val(im) } }
fn num_rank(n: &Num) -> u8 { match n { Num::Int(_) => 1, Num::Ratio(_) => 2, Num::Real(_) => 3, Num::Complex(_, _) => 4 } }
fn v_to_num(v: &V) -> Num { match v { V::Big(n) => n.clone(), V::Num(n) => if n.fract() == 0.0 && n.is_finite() { Num::Int(IBig::try_from(*n).unwrap_or(IBig::ZERO)) } else { Num::Ratio(RBig::simplest_from_f64(*n).unwrap_or(RBig::ZERO)) }, _ => Num::Int(IBig::ZERO) } }
fn ratio_to_real(r: &RBig) -> DBig { r.to_float::<dashu::float::round::mode::HalfAway, 10>(num_prec()).value() }
fn num_lift(n: Num, target: u8) -> Num { if num_rank(&n) >= target { return n; } match n { Num::Int(i) => if target == 2 { Num::Ratio(RBig::from(i)) } else { Num::Real(DBig::from(i).with_precision(num_prec()).value()) }, Num::Ratio(r) => Num::Real(ratio_to_real(&r)), other => other } }
fn num_promote(a: Num, b: Num) -> (Num, Num) { let t = num_rank(&a).max(num_rank(&b)); (num_lift(a, t), num_lift(b, t)) }
fn num_add(a: Num, b: Num) -> Num { match num_promote(a, b) { (Num::Int(a), Num::Int(b)) => Num::Int(a + b), (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a + b), (Num::Real(a), Num::Real(b)) => Num::Real(a + b), _ => Num::Int(IBig::ZERO) } }
fn num_sub(a: Num, b: Num) -> Num { match num_promote(a, b) { (Num::Int(a), Num::Int(b)) => Num::Int(a - b), (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a - b), (Num::Real(a), Num::Real(b)) => Num::Real(a - b), _ => Num::Int(IBig::ZERO) } }
fn num_mul(a: Num, b: Num) -> Num { match num_promote(a, b) { (Num::Int(a), Num::Int(b)) => Num::Int(a * b), (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a * b), (Num::Real(a), Num::Real(b)) => Num::Real(a * b), _ => Num::Int(IBig::ZERO) } }
fn num_div(a: Num, b: Num) -> Num { match num_promote(a, b) { (Num::Int(a), Num::Int(b)) => Num::Ratio(RBig::from(a) / RBig::from(b)), (Num::Ratio(a), Num::Ratio(b)) => Num::Ratio(a / b), (Num::Real(a), Num::Real(b)) => Num::Real(a.with_precision(num_prec()).value() / b.with_precision(num_prec()).value()), _ => Num::Int(IBig::ZERO) } }
fn num_neg(n: Num) -> Num { match n { Num::Int(a) => Num::Int(-a), Num::Ratio(a) => Num::Ratio(-a), Num::Real(a) => Num::Real(-a), Num::Complex(re, im) => Num::Complex(Box::new(v_neg(&re)), Box::new(v_neg(&im))) } }
fn num_as_i32(n: &Num) -> Option<i32> { match n { Num::Int(i) => i32::try_from(i).ok(), Num::Ratio(r) => if r.denominator() == &UBig::ONE { i32::try_from(r.numerator()).ok() } else { None }, _ => None } }
fn num_ipow(base: Num, e: i32) -> Num { if e == 0 { return Num::Int(IBig::ONE); } let neg = e < 0; let mut k = e.unsigned_abs(); let mut acc = Num::Int(IBig::ONE); let mut b = base; while k > 0 { if k & 1 == 1 { acc = num_mul(acc, b.clone()); } k >>= 1; if k > 0 { b = num_mul(b.clone(), b); } } if neg { num_div(Num::Int(IBig::ONE), acc) } else { acc } }
fn num_pow(base: Num, exp: Num) -> Num { if matches!(base, Num::Complex(_, _)) || matches!(exp, Num::Complex(_, _)) { let b = num_to_cbig(&base); return match num_as_i32(&exp) { Some(e) => cbig_to_num(&b.powi(IBig::from(e))), None => cbig_to_num(&b.powf(&num_to_cbig(&exp))) }; } if let Some(e) = num_as_i32(&exp) { return num_ipow(base, e); } if num_is_negative(&base) { return cbig_to_num(&Cplx::from(num_to_dbig(&base)).powf(&Cplx::from(num_to_dbig(&exp)))); } let base_real = num_to_dbig(&base); if let Num::Ratio(r) = &exp { if let Ok(q) = usize::try_from(r.denominator().clone()) { if (2..=64).contains(&q) { let root = base_real.nth_root(q); return Num::Real(root.powi(r.numerator().clone())); } } } Num::Real(base_real.powf(&num_to_dbig(&exp))) }
fn num_cmp(a: Num, b: Num) -> std::cmp::Ordering { match num_promote(a, b) { (Num::Int(a), Num::Int(b)) => a.cmp(&b), (Num::Ratio(a), Num::Ratio(b)) => a.cmp(&b), (Num::Real(a), Num::Real(b)) => a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal), _ => std::cmp::Ordering::Equal } }
fn v_big(v: &V) -> V { match v { V::Num(n) if n.fract() == 0.0 && n.is_finite() => V::Big(Num::Int(IBig::try_from(*n).unwrap_or(IBig::ZERO))), V::Str(s) => V::Big(Num::Int(IBig::from_str(s.trim()).unwrap_or(IBig::ZERO))), V::Big(Num::Int(i)) => V::Big(Num::Int(i.clone())), _ => V::Void } }
fn v_rational(a: &V, b: &V) -> V { let n = match v_big(a) { V::Big(Num::Int(i)) => i, _ => IBig::ZERO }; let d = match v_big(b) { V::Big(Num::Int(i)) => i, _ => IBig::ONE }; if d == IBig::ZERO { return V::Void; } V::Big(Num::Ratio(RBig::from(n) / RBig::from(d))) }
fn v_real(v: &V) -> V { match v { V::Num(n) => V::Big(Num::Real(DBig::from_str(&n.to_string()).map(|d| d.with_precision(num_prec()).value()).unwrap_or(DBig::ZERO))), V::Big(Num::Int(i)) => V::Big(Num::Real(DBig::from(i.clone()).with_precision(num_prec()).value())), V::Big(Num::Real(f)) => V::Big(Num::Real(f.clone())), _ => V::Void } }
fn v_is_tower(a: &V) -> bool { matches!(a, V::Big(_)) }
fn value_to_dbig(v: &V) -> DBig { match v { V::Num(n) => DBig::from_str(&n.to_string()).map(|d| d.with_precision(num_prec()).value()).unwrap_or(DBig::ZERO), V::Big(Num::Int(i)) => DBig::from(i.clone()).with_precision(num_prec()).value(), V::Big(Num::Ratio(r)) => ratio_to_real(r), V::Big(Num::Real(f)) => f.clone(), _ => DBig::ZERO } }
fn v_is_zero_val(v: &V) -> bool { match v { V::Num(n) => *n == 0.0, V::Big(n) => num_is_zero(n), V::Array(items) => items.iter().all(v_is_zero_val), _ => false } }
fn make_complex_v(re: V, im: V) -> V { V::Big(Num::Complex(Box::new(re), Box::new(im))) }
fn is_complex_v(v: &V) -> bool { matches!(v, V::Big(Num::Complex(_, _))) }
fn complex_parts(v: &V) -> (V, V) { match v { V::Big(Num::Complex(re, im)) => ((**re).clone(), (**im).clone()), other => (other.clone(), V::Num(0.0)) } }
fn part_binop(op: &str, a: &V, b: &V) -> V { match (a, b) { (V::Array(xs), V::Array(ys)) => V::Array(xs.iter().zip(ys.iter()).map(|(x, y)| part_binop(op, x, y)).collect()), (V::Array(xs), s) => V::Array(xs.iter().map(|x| part_binop(op, x, s)).collect()), (s, V::Array(ys)) => V::Array(ys.iter().map(|y| part_binop(op, s, y)).collect()), (V::Num(x), V::Num(y)) => V::Num(match op { "add" => x + y, "sub" => x - y, "mul" => x * y, "div" => x / y, _ => 0.0 }), _ => V::Big(match op { "add" => num_add(v_to_num(a), v_to_num(b)), "sub" => num_sub(v_to_num(a), v_to_num(b)), "mul" => num_mul(v_to_num(a), v_to_num(b)), "div" => num_div(v_to_num(a), v_to_num(b)), _ => Num::Int(IBig::ZERO) }) } }
fn part_eq(a: &V, b: &V) -> bool { matches!(v_eq(a, b), V::Bool(true)) }
fn complex_binop(op: &str, l: &V, r: &V) -> V { let (a, b) = complex_parts(l); let (c, d) = complex_parts(r); match op { "add" => make_complex_v(part_binop("add", &a, &c), part_binop("add", &b, &d)), "sub" => make_complex_v(part_binop("sub", &a, &c), part_binop("sub", &b, &d)), "mul" => { let ac = part_binop("mul", &a, &c); let bd = part_binop("mul", &b, &d); let ad = part_binop("mul", &a, &d); let bc = part_binop("mul", &b, &c); make_complex_v(part_binop("sub", &ac, &bd), part_binop("add", &ad, &bc)) }, "div" => { let denom = part_binop("add", &part_binop("mul", &c, &c), &part_binop("mul", &d, &d)); let re_num = part_binop("add", &part_binop("mul", &a, &c), &part_binop("mul", &b, &d)); let im_num = part_binop("sub", &part_binop("mul", &b, &c), &part_binop("mul", &a, &d)); make_complex_v(part_binop("div", &re_num, &denom), part_binop("div", &im_num, &denom)) }, "eq" => V::Bool(part_eq(&a, &c) && part_eq(&b, &d)), "ne" => V::Bool(!(part_eq(&a, &c) && part_eq(&b, &d))), "pow" => V::Big(num_pow(v_to_num(l), v_to_num(r))), _ => V::Void } }
fn pair_to_cbig(re: &V, im: &V) -> Cplx { Cplx::from_parts(value_to_dbig(re), value_to_dbig(im)) }
fn cbig_to_num(c: &Cplx) -> Num { let (re, im) = c.clone().into_parts(); Num::Complex(Box::new(V::Big(Num::Real(re))), Box::new(V::Big(Num::Real(im)))) }
fn num_to_cbig(n: &Num) -> Cplx { match n { Num::Complex(re, im) => pair_to_cbig(re, im), other => Cplx::from(num_to_dbig(other)) } }
fn num_to_dbig(n: &Num) -> DBig { match n { Num::Int(i) => DBig::from(i.clone()).with_precision(num_prec()).value(), Num::Ratio(r) => ratio_to_real(r), Num::Real(f) => f.clone(), Num::Complex(re, _) => value_to_dbig(re) } }
fn num_is_negative(n: &Num) -> bool { match n { Num::Int(i) => i < &IBig::ZERO, Num::Ratio(r) => r < &RBig::ZERO, Num::Real(f) => f < &DBig::ZERO, Num::Complex(_, _) => false } }
fn complex_transcend(re: &V, im: &V, f: impl Fn(&Cplx) -> Cplx) -> Num { if let (V::Array(rs), V::Array(is)) = (re, im) { let mut out_re = Vec::with_capacity(rs.len()); let mut out_im = Vec::with_capacity(rs.len()); for (r, i) in rs.iter().zip(is.iter()) { let (cr, ci) = f(&pair_to_cbig(r, i)).into_parts(); out_re.push(V::Big(Num::Real(cr))); out_im.push(V::Big(Num::Real(ci))); } Num::Complex(Box::new(V::Array(out_re)), Box::new(V::Array(out_im))) } else { cbig_to_num(&f(&pair_to_cbig(re, im))) } }
fn scalar_complex_display(re: &V, im: &V) -> String { Cplx::from_parts(value_to_dbig(re), value_to_dbig(im)).to_string() }
fn complex_display(re: &V, im: &V) -> String { if let (V::Array(rs), V::Array(is)) = (re, im) { let parts: Vec<String> = rs.iter().zip(is.iter()).map(|(r, i)| scalar_complex_display(r, i)).collect(); format!("[{}]", parts.join(", ")) } else { scalar_complex_display(re, im) } }
fn num_sqrt(n: &Num) -> Num { match n { Num::Complex(re, im) => complex_transcend(re, im, |c| c.sqrt()), real if num_is_negative(real) => cbig_to_num(&Cplx::from(num_to_dbig(real)).sqrt()), real => Num::Real(num_to_dbig(real).sqrt()) } }
fn num_cbrt(n: &Num) -> Num { match n { Num::Complex(re, im) => { let third = Cplx::from(ratio_to_real(&(RBig::from(IBig::ONE) / RBig::from(IBig::from(3))))); complex_transcend(re, im, |c| c.powf(&third)) }, real => Num::Real(num_to_dbig(real).nth_root(3)) } }
fn num_ln(n: &Num) -> Num { match n { Num::Complex(re, im) => complex_transcend(re, im, |c| c.ln()), real => { let d = num_to_dbig(real); if d < DBig::ZERO { cbig_to_num(&Cplx::from(d).ln()) } else { Num::Real(d.ln()) } } } }
fn num_trig(name: &str, n: &Num) -> Num { if let Num::Complex(re, im) = n { return match name { "sin" => complex_transcend(re, im, |c| c.sin()), "cos" => complex_transcend(re, im, |c| c.cos()), "tan" => complex_transcend(re, im, |c| c.tan()), "asin" => complex_transcend(re, im, |c| c.asin()), "acos" => complex_transcend(re, im, |c| c.acos()), "atan" => complex_transcend(re, im, |c| c.atan()), _ => Num::Int(IBig::ZERO) }; } let d = num_to_dbig(n); if matches!(name, "asin" | "acos") && (d > DBig::ONE || d < -DBig::ONE) { let c = Cplx::from(d); return cbig_to_num(&if name == "asin" { c.asin() } else { c.acos() }); } Num::Real(match name { "sin" => d.sin(), "cos" => d.cos(), "tan" => d.tan(), "asin" => d.asin(), "acos" => d.acos(), "atan" => d.atan(), _ => d }) }
fn num_abs(n: &Num) -> Num { match n { Num::Int(i) => Num::Int(if i < &IBig::ZERO { -i.clone() } else { i.clone() }), Num::Ratio(r) => Num::Ratio(if r < &RBig::ZERO { -r.clone() } else { r.clone() }), Num::Real(f) => Num::Real(if f < &DBig::ZERO { -f.clone() } else { f.clone() }), Num::Complex(re, im) => { let r = value_to_dbig(re); let i = value_to_dbig(im); Num::Real((r.clone() * r + i.clone() * i).sqrt()) } } }
fn num_floor(n: &Num) -> Num { match n { Num::Int(i) => Num::Int(i.clone()), Num::Ratio(r) => Num::Int(r.floor()), Num::Real(f) => Num::Real(f.floor()), Num::Complex(re, _) => num_floor(&v_to_num(re)) } }
fn num_ceil(n: &Num) -> Num { match n { Num::Int(i) => Num::Int(i.clone()), Num::Ratio(r) => Num::Int(r.ceil()), Num::Real(f) => Num::Real(f.ceil()), Num::Complex(re, _) => num_ceil(&v_to_num(re)) } }
fn num_round(n: &Num) -> Num { match n { Num::Int(i) => Num::Int(i.clone()), Num::Ratio(r) => Num::Int(r.round()), Num::Real(f) => Num::Real(f.round()), Num::Complex(re, _) => num_round(&v_to_num(re)) } }
fn v_tower_math(name: &str, a: &[V]) -> Option<V> { let x = a.get(0)?; if !matches!(x, V::Big(_)) { return None; } let n = v_to_num(x); let r = match name { "sqrt" => num_sqrt(&n), "cbrt" => num_cbrt(&n), "abs" => num_abs(&n), "ln" => { if num_is_zero(&n) { return None; } num_ln(&n) }, "sin" | "cos" | "tan" | "asin" | "acos" | "atan" => num_trig(name, &n), "floor" | "ceil" | "round" => { if a.len() >= 2 { return None; } match name { "floor" => num_floor(&n), "ceil" => num_ceil(&n), _ => num_round(&n) } }, _ => return None }; Some(V::Big(r)) }
"#;

fn dashu_header() -> String {
    PRELUDE_HEADER
        .replace("    Num(f64),\n", "    Num(f64),\n    Big(Num),\n")
        .replace(
            "            V::Num(n) => write!(f, \"{}\", n),\n",
            "            V::Num(n) => write!(f, \"{}\", n),\n            V::Big(n) => write!(f, \"{}\", num_display(n)),\n",
        )
}

fn dashu_overrides() -> Vec<(&'static str, String)> {
    let mut ov: Vec<(&'static str, String)> = vec![
        ("v_num", r#"fn v_num(v: &V) -> f64 { match v { V::Num(n) => *n, V::Big(n) => num_to_f64(n), V::Spice(n, _) => *n, V::Bool(b) => if *b { 1.0 } else { 0.0 }, _ => 0.0 } }"#.into()),
        ("v_neg", r#"fn v_neg(a: &V) -> V { if let Some(r) = v_unop_overload("neg", a) { return r; } if let V::Big(n) = a { return V::Big(num_neg(n.clone())); } V::Num(-v_num(a)) }"#.into()),
        ("v_add", r#"fn v_add(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("add", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return complex_binop("add", a, b); } match (a, b) { (V::Str(s1), V::Str(s2)) => V::Str(format!("{}{}", s1, s2)), (V::Str(s), o) => V::Str(format!("{}{}", s, o)), (o, V::Str(s)) => V::Str(format!("{}{}", o, s)), (V::Array(a1), V::Array(a2)) => V::Array([a1.as_slice(), a2.as_slice()].concat()), (V::Array(a1), o) => { let mut v = a1.clone(); v.push(o.clone()); V::Array(v) }, (o, V::Array(a2)) => { let mut v = vec![o.clone()]; v.extend(a2.iter().cloned()); V::Array(v) }, _ if v_is_tower(a) || v_is_tower(b) => V::Big(num_add(v_to_num(a), v_to_num(b))), _ => v_spice_arith("add", a, b) } }"#.into()),
        ("v_sub", r#"fn v_sub(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("sub", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return complex_binop("sub", a, b); } if v_is_tower(a) || v_is_tower(b) { return V::Big(num_sub(v_to_num(a), v_to_num(b))); } v_spice_arith("sub", a, b) }"#.into()),
        ("v_mul", r#"fn v_mul(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("mul", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return complex_binop("mul", a, b); } if v_is_tower(a) || v_is_tower(b) { return V::Big(num_mul(v_to_num(a), v_to_num(b))); } v_spice_arith("mul", a, b) }"#.into()),
        ("v_div", r#"fn v_div(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("div", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return complex_binop("div", a, b); } if v_is_tower(a) || v_is_tower(b) { return V::Big(num_div(v_to_num(a), v_to_num(b))); } v_spice_arith("div", a, b) }"#.into()),
        ("v_pow", r#"fn v_pow(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("pow", a, b) { return r; } if v_is_tower(a) || v_is_tower(b) { return V::Big(num_pow(v_to_num(a), v_to_num(b))); } v_spice_arith("pow", a, b) }"#.into()),
        ("v_eq", r#"fn v_eq(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("eq", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return complex_binop("eq", a, b); } if v_is_tower(a) || v_is_tower(b) { return V::Bool(num_cmp(v_to_num(a), v_to_num(b)) == std::cmp::Ordering::Equal); } if v_is_spice(a) || v_is_spice(b) { return V::Bool(v_num(a) == v_num(b)); } V::Bool(a == b) }"#.into()),
        ("v_neq", r#"fn v_neq(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("ne", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return complex_binop("ne", a, b); } if v_is_tower(a) || v_is_tower(b) { return V::Bool(num_cmp(v_to_num(a), v_to_num(b)) != std::cmp::Ordering::Equal); } if v_is_spice(a) || v_is_spice(b) { return V::Bool(v_num(a) != v_num(b)); } V::Bool(a != b) }"#.into()),
        ("v_lt", r#"fn v_lt(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("lt", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return V::Void; } if v_is_tower(a) || v_is_tower(b) { return V::Bool(num_cmp(v_to_num(a), v_to_num(b)) == std::cmp::Ordering::Less); } V::Bool(v_num(a) < v_num(b)) }"#.into()),
        ("v_gt", r#"fn v_gt(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("gt", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return V::Void; } if v_is_tower(a) || v_is_tower(b) { return V::Bool(num_cmp(v_to_num(a), v_to_num(b)) == std::cmp::Ordering::Greater); } V::Bool(v_num(a) > v_num(b)) }"#.into()),
        ("v_lte", r#"fn v_lte(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("le", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return V::Void; } if v_is_tower(a) || v_is_tower(b) { return V::Bool(num_cmp(v_to_num(a), v_to_num(b)) != std::cmp::Ordering::Greater); } V::Bool(v_num(a) <= v_num(b)) }"#.into()),
        ("v_gte", r#"fn v_gte(a: &V, b: &V) -> V { if let Some(r) = v_binop_overload("ge", a, b) { return r; } if is_complex_v(a) || is_complex_v(b) { return V::Void; } if v_is_tower(a) || v_is_tower(b) { return V::Bool(num_cmp(v_to_num(a), v_to_num(b)) != std::cmp::Ordering::Less); } V::Bool(v_num(a) >= v_num(b)) }"#.into()),
    ];
    if let Some((_, body)) = split_runtime_fns(PRELUDE_FNS).into_iter().find(|(n, _)| n == "v_builtin_call") {
        let wrapped = body.replacen(
            "fn v_builtin_call(name: &str, a: &[V]) -> Option<V> {",
            "fn v_builtin_call(name: &str, a: &[V]) -> Option<V> {\n    if let Some(__t) = v_tower_math(name, a) { return Some(__t); }",
            1,
        );
        ov.push(("v_builtin_call", wrapped));
    }
    ov
}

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
    fn cbrt_lowers_to_dispatch() {
        assert!(dec("let r = cbrt(27)").contains("v_builtin_call(\"cbrt\""));
    }

    #[test]
    fn e_constant_emits() {
        assert!(dec("let x = e").contains("std::f64::consts::E"));
    }

    #[test]
    #[ignore = "compiles a temp cargo crate against dashu; run with --ignored"]
    fn dashu_tower_compiles_and_runs() {
        let src = "use dashu\n\
fn big_pow() {\n    return big(2) ^ 100\n}\n\
fn exact() {\n    return rational(1, 3) + rational(1, 6)\n}\n\
fn cmp() {\n    return big(5) == 5\n}\n\
fn root2() {\n    return sqrt(big(2))\n}\n\
fn cmul() {\n    return (big(1);big(2)) * (big(3);big(4))\n}";
        let d = decompose(src).expect("decompose failed");
        assert!(d.needs_dashu);
        let mut code = d.code;
        code.push_str(
            "\nfn main() {\n    println!(\"{}\", big_pow());\n    println!(\"{}\", exact());\n    println!(\"{}\", cmp());\n    println!(\"{}\", root2());\n    println!(\"{}\", cmul());\n}\n",
        );

        let dir = std::env::temp_dir().join(format!("acord-dashu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"adashu\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndashu = { version = \"0.5\", features = [\"num-order\"] }\n",
        )
        .unwrap();
        std::fs::write(dir.join("src/main.rs"), &code).unwrap();

        let run = std::process::Command::new("cargo")
            .arg("run")
            .arg("--quiet")
            .current_dir(&dir)
            .output();
        let run = match run {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        if !run.status.success() {
            let err = String::from_utf8_lossy(&run.stderr).to_string();
            std::fs::remove_dir_all(&dir).ok();
            panic!("generated dashu crate failed to build/run:\n{}", err);
        }
        let out = String::from_utf8_lossy(&run.stdout).to_string();
        std::fs::remove_dir_all(&dir).ok();
        assert!(out.contains("1267650600228229401496703205376"), "big(2)^100: {}", out);
        assert!(out.contains("1/2"), "1/3+1/6: {}", out);
        assert!(out.contains("true"), "big(5)==5: {}", out);
        assert!(out.contains("1.41421"), "sqrt(big(2)): {}", out);
        assert!(out.contains("-5") && out.contains("10"), "(1;2)*(3;4): {}", out);
    }

    #[test]
    fn external_crate_via_use_crate() {
        let d = decompose("use crate::serde\nlet x = 1").unwrap();
        assert_eq!(d.crate_deps, vec!["serde".to_string()]);
        assert!(d.code.contains("use serde;"), "{}", d.code);
        assert!(!d.code.contains("mod crate"), "{}", d.code);
    }

    #[test]
    fn library_emits_dispatch_shim() {
        let out = decompose_library("fn dbl(x) {\n    return x * 2\n}").unwrap().code;
        assert!(out.contains("pub fn __acord_dispatch(name: &str, args: &[V]) -> V"), "{}", out);
        assert!(out.contains("\"dbl\" => dbl("), "{}", out);
        assert!(out.contains("pub extern \"C\" fn acord_call_num"), "{}", out);
    }

    #[test]
    #[ignore = "compiles a temp crate; run with --ignored"]
    fn library_compiles_and_dispatches() {
        let src = "fn dbl(x) {\n    return x * 2\n}\nfn add(a, b) {\n    return a + b\n}\nfn pair(x) {\n    return [x, x]\n}";
        let d = decompose_library(src).expect("decompose failed");
        let mut code = d.code;
        code.push_str(
            "\nfn main() {\n    let mut o = 0.0f64;\n    let ok1 = acord_call_num(\"dbl\".as_ptr(), 3, [21.0f64].as_ptr(), 1, &mut o);\n    println!(\"dbl {} {}\", ok1, o);\n    let ok2 = acord_call_num(\"pair\".as_ptr(), 4, [5.0f64].as_ptr(), 1, &mut o);\n    println!(\"pair {}\", ok2);\n    println!(\"add {}\", v_num(&__acord_dispatch(\"add\", &[V::Num(2.0), V::Num(40.0)])));\n}\n",
        );

        let dir = std::env::temp_dir().join(format!("acord-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"alib\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("src/main.rs"), &code).unwrap();

        let run = std::process::Command::new("cargo")
            .arg("run")
            .arg("--quiet")
            .current_dir(&dir)
            .output();
        let run = match run {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        if !run.status.success() {
            let err = String::from_utf8_lossy(&run.stderr).to_string();
            std::fs::remove_dir_all(&dir).ok();
            panic!("generated library failed to build/run:\n{}", err);
        }
        let out = String::from_utf8_lossy(&run.stdout).to_string();
        std::fs::remove_dir_all(&dir).ok();
        assert!(out.contains("dbl 1 42"), "numeric dispatch: {}", out);
        assert!(out.contains("pair 0"), "non-numeric result must report 0: {}", out);
        assert!(out.contains("add 42"), "by-name dispatch: {}", out);
    }

    #[test]
    #[ignore = "builds and dlopens a cdylib; run with --ignored"]
    fn compiled_library_loads_and_calls() {
        let src = "fn dbl(x) {\n    return x * 2\n}\nfn pair(x) {\n    return [x, x]\n}";
        let d = decompose_library(src).expect("decompose failed");

        let dir = std::env::temp_dir().join(format!("acord-cdylib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"acdl\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &d.code).unwrap();

        let build = std::process::Command::new("cargo")
            .arg("build")
            .arg("--quiet")
            .current_dir(&dir)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        if !build.status.success() {
            let err = String::from_utf8_lossy(&build.stderr).to_string();
            std::fs::remove_dir_all(&dir).ok();
            panic!("cdylib build failed:\n{}", err);
        }

        let debug = dir.join("target").join("debug");
        let lib_path = std::fs::read_dir(&debug)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| {
                p.extension()
                    .and_then(|x| x.to_str())
                    .map(|x| matches!(x, "dylib" | "so" | "dll"))
                    .unwrap_or(false)
            })
            .expect("no dynamic library produced");

        let lib = unsafe { CompiledLibrary::load(&lib_path) }.expect("load");
        assert_eq!(lib.call_num("dbl", &[21.0]), Some(42.0));
        assert_eq!(lib.call_num("pair", &[5.0]), None);
        assert_eq!(lib.call_num("nonexistent", &[1.0]), None);
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "builds and dlopens a cdylib; run with --ignored"]
    fn compiled_jit_declines_stale_functions() {
        use acord_core::interp::definition_fingerprints;

        let src = "fn sq(x) {\n    return x * x\n}";
        let d = decompose_library(src).expect("decompose failed");
        let baked = definition_fingerprints(&parse_program(src).unwrap());

        let dir = std::env::temp_dir().join(format!("acord-jit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"ajit\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n",
        )
        .unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &d.code).unwrap();

        let build = std::process::Command::new("cargo")
            .arg("build")
            .arg("--quiet")
            .current_dir(&dir)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        if !build.status.success() {
            let err = String::from_utf8_lossy(&build.stderr).to_string();
            std::fs::remove_dir_all(&dir).ok();
            panic!("cdylib build failed:\n{}", err);
        }

        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| {
                p.extension()
                    .and_then(|x| x.to_str())
                    .map(|x| matches!(x, "dylib" | "so" | "dll"))
                    .unwrap_or(false)
            })
            .expect("no dynamic library produced");

        let lib = unsafe { CompiledLibrary::load(&lib_path) }.expect("load");
        let jit = CompiledJit::new(lib, baked.clone());

        assert_eq!(jit.call_num("sq", &[5.0]), Some(25.0));

        let edited = definition_fingerprints(&parse_program("fn sq(x) {\n    return x * x * x\n}").unwrap());
        jit.set_current(edited);
        assert_eq!(jit.call_num("sq", &[5.0]), None);

        jit.set_current(baked);
        assert_eq!(jit.call_num("sq", &[5.0]), Some(25.0));

        drop(jit);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tower_constructors_error_without_dashu() {
        assert!(decompose("let x = big(2)").is_err());
        assert!(decompose("let z = complex(0, 1)").is_err());
        assert!(decompose("let r = 3;4").is_err());
        assert!(decompose("let n = 100000000000000000000").is_err());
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
    fn two_arg_math_builtins_lower_to_dispatch() {
        // every new 2-arg math builtin must route through the runtime dispatcher,
        // keeping the compiled prelude in parity with the interpreter.
        for src in [
            "let r = atan2(1, 1)",
            "let r = hypot(3, 4)",
            "let r = pow(2, 8)",
            "let r = pow(5)",
            "let r = copysign(3, -1)",
            "let r = fmod(7, 3)",
            "let r = log(8, 2)",
        ] {
            let out = dec(src);
            assert!(out.contains("v_builtin_call("), "`{src}` did not route through v_builtin_call:\n{out}");
        }
        assert!(dec("let r = atan2(1, 1)").contains("v_builtin_call(\"atan2\""));
        assert!(dec("let r = hypot(3, 4)").contains("v_builtin_call(\"hypot\""));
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
    fn use_spice_is_not_a_module() {
        let r = dec_full("use spice\nlet x = 1");
        assert!(!r.code.contains("mod spice"), "spice must not become a rust module");
        assert!(r.deps.is_empty(), "spice must not be reported as a dependency");
    }

    #[test]
    fn use_ring_is_not_a_module() {
        let r = dec_full("use ring");
        assert!(!r.code.contains("mod ring"));
        assert!(r.deps.is_empty());
    }

    #[test]
    fn builtins_compile_and_run() {
        let src = "\
fn dbl(x) {
    return x * 2
}
fn add(a, b) {
    return a + b
}
fn scalars() {
    let arr = [1, 2, 3, 4]
    return sum(arr) + sqrt(16) + cos(0)
}
fn doubled() {
    let arr = [1, 2, 3]
    return map(arr, dbl)
}
fn folded() {
    let arr = [1, 2, 3, 4]
    return fold(arr, 0, add)
}
fn pushed() {
    let a = [1]
    return push(a, 2)
}
fn pi_val() {
    return pi
}
";
        let mut code = decompose(src).unwrap().code;
        code.push_str(r#"
fn main() {
    assert_eq!(scalars(), V::Num(15.0));
    assert_eq!(doubled(), V::Array(vec![V::Num(2.0), V::Num(4.0), V::Num(6.0)]));
    assert_eq!(folded(), V::Num(10.0));
    assert_eq!(pushed(), V::Array(vec![V::Num(1.0), V::Num(2.0)]));
    assert_eq!(pi_val(), V::Num(std::f64::consts::PI));
    println!("OK");
}
"#);
        let dir = std::env::temp_dir().join(format!("acord-dec-bi-{}", std::process::id()));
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
    fn spice_ring_and_hof_builtins_compile_and_run() {
        let src = "\
use spice
use ring
fn sq(x) {
    return x * x
}
fn voltage() {
    let v = 5V
    let i = 2A
    return v * i
}
fn ringo() {
    let r = ring(3)
    let filled = iter([1, 2, 3, 4], sq, r)
    return peek(filled)
}
fn mapped() {
    return map([1, 4, 9], sqrt)
}
";
        let mut code = decompose(src).unwrap().code;
        assert!(!code.contains("mod spice"), "use spice must not emit a module");
        assert!(!code.contains("mod ring"), "use ring must not emit a module");
        code.push_str(r#"
fn main() {
    assert_eq!(voltage(), V::Spice(10.0, "V\u{b7}A".into()));
    assert_eq!(ringo(), V::Array(vec![V::Num(4.0), V::Num(9.0), V::Num(16.0)]));
    assert_eq!(mapped(), V::Array(vec![V::Num(1.0), V::Num(2.0), V::Num(3.0)]));
    println!("OK");
}
"#);
        let dir = std::env::temp_dir().join(format!("acord-dec-sr-{}", std::process::id()));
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

    #[test]
    fn qualified_without_hook_is_error() {
        let err = match decompose("let x = a::B") {
            Err(e) => e,
            Ok(_) => panic!("expected an error for an unlowered qualified path"),
        };
        assert!(err.contains("qualified path"), "unexpected error: {err}");
    }

    struct QualifiedLower;
    impl DecomposeHook for QualifiedLower {
        fn expr(&self, expr: &Expr) -> Option<String> {
            match expr {
                Expr::Qualified(base, seg) => Some(format!("rt_resolve({:?}, {:?})", base, seg)),
                _ => None,
            }
        }
    }

    #[test]
    fn qualified_lowered_by_hook() {
        let out = decompose_with("let x = a::B", &QualifiedLower).unwrap().code;
        assert!(out.contains("let mut x = rt_resolve(\"a\", \"B\");"), "got:\n{out}");
    }

    #[test]
    fn qualified_field_lowered_by_hook() {
        let out = decompose_with("let x = a::B.c", &QualifiedLower).unwrap().code;
        assert!(out.contains("v_field(&rt_resolve(\"a\", \"B\"), \"c\")"), "got:\n{out}");
    }
}
