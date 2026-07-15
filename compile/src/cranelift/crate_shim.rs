use std::collections::HashSet;

use acord_core::interp::{Expr, Stmt};

pub const ABI_SIZE: u32 = 40;
pub const ABI_ALIGN_SHIFT: u8 = 3;
pub const ABI_OFF_TAG: i32 = 0;
pub const ABI_OFF_NUM: i32 = 8;
pub const ABI_OFF_PTR: i32 = 16;
pub const ABI_OFF_LEN: i32 = 24;
pub const ABI_OFF_HANDLE: i32 = 32;

pub const ABI_PRELUDE: &str = r#"#![allow(dead_code)]

#[repr(C)]
pub struct Abi {
    pub tag: u8,
    pub num: f64,
    pub ptr: *const u8,
    pub len: usize,
    pub handle: u64,
}

impl Abi {
    #[inline]
    pub fn void() -> Abi { Abi { tag: 0, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: 0 } }
    #[inline]
    pub fn num(n: f64) -> Abi { Abi { tag: 1, num: n, ptr: std::ptr::null(), len: 0, handle: 0 } }
    #[inline]
    pub fn boolean(b: bool) -> Abi { Abi { tag: 2, num: if b { 1.0 } else { 0.0 }, ptr: std::ptr::null(), len: 0, handle: 0 } }
}

pub trait IntoAbi { fn into_abi(self) -> Abi; }
impl IntoAbi for f64 { #[inline] fn into_abi(self) -> Abi { Abi::num(self) } }
impl IntoAbi for f32 { #[inline] fn into_abi(self) -> Abi { Abi::num(self as f64) } }
impl IntoAbi for bool { #[inline] fn into_abi(self) -> Abi { Abi::boolean(self) } }

pub trait FromAbi { fn from_abi(a: &Abi) -> Self; }
impl FromAbi for f64 { #[inline] fn from_abi(a: &Abi) -> f64 { a.num } }
impl FromAbi for f32 { #[inline] fn from_abi(a: &Abi) -> f32 { a.num as f32 } }
impl FromAbi for bool { #[inline] fn from_abi(a: &Abi) -> bool { a.num != 0.0 } }

macro_rules! acord_int_abi {
    ($($t:ty),*) => {
        $(
            impl IntoAbi for $t { #[inline] fn into_abi(self) -> Abi { Abi::num(self as f64) } }
            impl FromAbi for $t { #[inline] fn from_abi(a: &Abi) -> $t { a.num as $t } }
        )*
    };
}
acord_int_abi!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);
"#;

pub struct CrateCall {
    pub mangled: String,
    pub rust_path: String,
    pub arity: usize,
}

pub fn mangle(segments_after_crate: &[String]) -> String {
    let mut s = String::from("acord");
    for seg in segments_after_crate {
        s.push_str("__");
        s.push_str(&seg.replace('-', "_"));
    }
    s
}

fn rust_path(segments_after_crate: &[String]) -> String {
    segments_after_crate
        .iter()
        .map(|s| s.replace('-', "_"))
        .collect::<Vec<_>>()
        .join("::")
}

pub fn collect_crate_calls(stmts: &[Stmt]) -> Vec<CrateCall> {
    let mut out: Vec<CrateCall> = Vec::new();
    for s in stmts {
        walk_stmt(s, &mut out);
    }
    out.sort_by(|a, b| a.mangled.cmp(&b.mangled));
    out.dedup_by(|a, b| a.mangled == b.mangled);
    out
}

pub fn crate_deps(stmts: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    for s in stmts {
        if let Stmt::Use(segs, _) = s {
            if segs.first().map(|s| s.as_str()) == Some("crate") && segs.len() >= 2 {
                if !out.contains(&segs[1]) {
                    out.push(segs[1].clone());
                }
            }
        }
    }
    out
}

pub fn emit_shim(calls: &[CrateCall]) -> String {
    let mut out = String::from(ABI_PRELUDE);
    out.push('\n');
    for c in calls {
        out.push_str(&emit_wrapper(c));
        out.push('\n');
    }
    out
}

fn emit_wrapper(c: &CrateCall) -> String {
    let call_args: Vec<String> =
        (0..c.arity).map(|i| format!("FromAbi::from_abi(&s[{i}])")).collect();
    let bind = if c.arity > 0 {
        "        let s = unsafe { std::slice::from_raw_parts(args, n) };\n".to_string()
    } else {
        "        let _ = (args, n);\n".to_string()
    };
    format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}(out: *mut Abi, args: *const Abi, n: usize) {{\n    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{\n{bind}        {path}({args}).into_abi()\n    }}))\n    .unwrap_or_else(|_| Abi::void());\n    unsafe {{ std::ptr::write(out, r); }}\n}}\n",
        mangled = c.mangled,
        bind = bind,
        path = c.rust_path,
        args = call_args.join(", "),
    )
}

fn crate_call(e: &Expr) -> Option<CrateCall> {
    let Expr::Path { segments, args: Some(args) } = e else { return None };
    if segments.first().map(|s| s.as_str()) != Some("crate") || segments.len() < 2 {
        return None;
    }
    let rest = &segments[1..];
    Some(CrateCall {
        mangled: mangle(rest),
        rust_path: rust_path(rest),
        arity: args.len(),
    })
}

fn walk_stmt(s: &Stmt, out: &mut Vec<CrateCall>) {
    match s {
        Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
            walk_expr(e, out)
        }
        Stmt::While(c, b) => {
            walk_expr(c, out);
            b.iter().for_each(|s| walk_stmt(s, out));
        }
        Stmt::IfElse(c, t, e) => {
            walk_expr(c, out);
            t.iter().for_each(|s| walk_stmt(s, out));
            if let Some(e) = e {
                e.iter().for_each(|s| walk_stmt(s, out));
            }
        }
        Stmt::ForLoop(_, it, b) => {
            walk_expr(it, out);
            b.iter().for_each(|s| walk_stmt(s, out));
        }
        Stmt::FnDef { body, .. } => body.iter().for_each(|s| walk_stmt(s, out)),
        _ => {}
    }
}

fn walk_expr(e: &Expr, out: &mut Vec<CrateCall>) {
    if let Some(c) = crate_call(e) {
        out.push(c);
    }
    match e {
        Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| walk_expr(a, out)),
        Expr::Call(_, args) => args.iter().for_each(|a| walk_expr(a, out)),
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            walk_expr(a, out);
            walk_expr(b, out);
        }
        Expr::UnaryOp(_, a) | Expr::Field(a, _) | Expr::IsCheck(a, _) => walk_expr(a, out),
        Expr::Array(xs) => xs.iter().for_each(|x| walk_expr(x, out)),
        Expr::Struct(fs) => fs.iter().for_each(|(_, v)| walk_expr(v, out)),
        _ => {}
    }
}

pub fn shim_symbol_names(calls: &[CrateCall]) -> HashSet<String> {
    calls.iter().map(|c| c.mangled.clone()).collect()
}
