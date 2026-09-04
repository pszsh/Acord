use std::collections::{HashMap, HashSet};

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
    pub fn unit() -> Abi { Abi { tag: 6, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 } }
    #[inline]
    pub fn num(n: f64) -> Abi { Abi { tag: 1, num: n, ptr: std::ptr::null(), len: 0, handle: 0 } }
    #[inline]
    pub fn boolean(b: bool) -> Abi { Abi { tag: 2, num: if b { 1.0 } else { 0.0 }, ptr: std::ptr::null(), len: 0, handle: 0 } }
}

pub trait IntoAbi { fn into_abi(self) -> Abi; }
impl IntoAbi for f64 { #[inline] fn into_abi(self) -> Abi { Abi::num(self) } }
impl IntoAbi for f32 { #[inline] fn into_abi(self) -> Abi { Abi::num(self as f64) } }
impl IntoAbi for bool { #[inline] fn into_abi(self) -> Abi { Abi::boolean(self) } }
impl IntoAbi for () { #[inline] fn into_abi(self) -> Abi { Abi::unit() } }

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

impl IntoAbi for Vec<f64> {
    #[inline]
    fn into_abi(self) -> Abi {
        RETBUF.with(|r| {
            let mut r = r.borrow_mut();
            r.push(self);
            let v = r.last().unwrap();
            Abi { tag: 5, num: f64::NAN, ptr: v.as_ptr() as *const u8, len: v.len(), handle: 0 }
        })
    }
}
impl FromAbi for Vec<f64> {
    #[inline]
    fn from_abi(a: &Abi) -> Vec<f64> {
        if a.ptr.is_null() || a.len == 0 {
            return Vec::new();
        }
        unsafe { std::slice::from_raw_parts(a.ptr as *const f64, a.len).to_vec() }
    }
}

fn acord_str_abi(s: String) -> Abi {
    STRBUF.with(|b| {
        let mut b = b.borrow_mut();
        b.push(s);
        let s = b.last().unwrap();
        Abi { tag: 3, num: f64::NAN, ptr: s.as_ptr(), len: s.len(), handle: 0 }
    })
}
impl IntoAbi for String {
    #[inline]
    fn into_abi(self) -> Abi { acord_str_abi(self) }
}
impl FromAbi for String {
    #[inline]
    fn from_abi(a: &Abi) -> String {
        if a.ptr.is_null() || a.len == 0 {
            return String::new();
        }
        let bytes = unsafe { std::slice::from_raw_parts(a.ptr, a.len) };
        String::from_utf8_lossy(bytes).into_owned()
    }
}

impl Abi {
    #[inline]
    pub fn handle(h: u64) -> Abi { Abi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h } }
}

thread_local! {
    static OBJECTS: std::cell::RefCell<Vec<Option<(Box<dyn std::any::Any>, &'static str)>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static FREELIST: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
    static RETBUF: std::cell::RefCell<Vec<Vec<f64>>> = const { std::cell::RefCell::new(Vec::new()) };
    static STRBUF: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[no_mangle]
pub extern "C" fn acord__obj_reset() {
    OBJECTS.with(|o| o.borrow_mut().clear());
    FREELIST.with(|f| f.borrow_mut().clear());
}

#[no_mangle]
pub extern "C" fn acord__retbuf_reset() {
    RETBUF.with(|r| r.borrow_mut().clear());
}

#[no_mangle]
pub extern "C" fn acord__strbuf_reset() {
    STRBUF.with(|s| s.borrow_mut().clear());
}

fn acord_obj_store(o: Box<dyn std::any::Any>, ty: &'static str) -> u64 {
    if let Some(i) = FREELIST.with(|f| f.borrow_mut().pop()) {
        OBJECTS.with(|t| t.borrow_mut()[i] = Some((o, ty)));
        return i as u64;
    }
    OBJECTS.with(|t| {
        let mut t = t.borrow_mut();
        t.push(Some((o, ty)));
        (t.len() - 1) as u64
    })
}

fn acord_obj_take<T: std::any::Any>(h: u64) -> T {
    let (o, _) = OBJECTS.with(|t| t.borrow_mut()[h as usize].take()).unwrap();
    FREELIST.with(|f| f.borrow_mut().push(h as usize));
    *o.downcast::<T>().unwrap()
}

#[no_mangle]
pub extern "C" fn acord__obj_typename(h: u64, out: *mut Abi) {
    let (ptr, len) = OBJECTS.with(|t| {
        t.borrow()
            .get(h as usize)
            .and_then(|o| o.as_ref())
            .map(|(_, ty)| (ty.as_ptr(), ty.len()))
            .unwrap_or((std::ptr::null(), 0))
    });
    unsafe {
        std::ptr::write(out, Abi { tag: 3, num: f64::NAN, ptr, len, handle: 0 });
    }
}

pub struct Wrap<T>(pub T);

pub trait ViaScalar {
    fn to_abi(&self) -> Abi;
}
impl<T: IntoAbi + Clone> ViaScalar for Wrap<T> {
    #[inline]
    fn to_abi(&self) -> Abi { self.0.clone().into_abi() }
}

pub trait ViaHandle {
    fn to_abi(&self) -> Abi;
}
impl<T: std::any::Any + Clone> ViaHandle for &Wrap<T> {
    #[inline]
    fn to_abi(&self) -> Abi {
        Abi::handle(acord_obj_store(Box::new(self.0.clone()), std::any::type_name::<T>()))
    }
}

pub trait AbiTag {
    const TAG: u8;
}
impl AbiTag for f64 { const TAG: u8 = 1; }
impl AbiTag for f32 { const TAG: u8 = 1; }
impl AbiTag for bool { const TAG: u8 = 2; }
impl AbiTag for () { const TAG: u8 = 6; }
impl AbiTag for String { const TAG: u8 = 3; }
impl AbiTag for Vec<f64> { const TAG: u8 = 5; }
macro_rules! acord_int_tag {
    ($($t:ty),*) => { $( impl AbiTag for $t { const TAG: u8 = 1; } )* };
}
acord_int_tag!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

pub struct Probe<T>(pub std::marker::PhantomData<T>);
pub trait ProbeScalar {
    fn tag(&self) -> u8;
}
impl<T: AbiTag> ProbeScalar for Probe<T> {
    #[inline]
    fn tag(&self) -> u8 { T::TAG }
}
pub trait ProbeHandle {
    fn tag(&self) -> u8;
}
impl<T> ProbeHandle for &Probe<T> {
    #[inline]
    fn tag(&self) -> u8 { 4 }
}
"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArgKind {
    Scalar,
    Handle,
    HandleRef,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Member {
    #[default]
    Path,
    Method,
    Field,
}

#[derive(Clone, Debug)]
pub struct CrateCall {
    pub mangled: String,
    pub rust_path: String,
    pub arity: usize,
    pub arg_kinds: Vec<ArgKind>,
    pub member: Member,
}

pub fn classify_arg_kinds(calls: &mut [CrateCall], lib: &libloading::Library) {
    for c in calls.iter_mut() {
        let sym = format!("{}__argkinds", c.mangled);
        if let Ok(f) = unsafe { lib.get::<unsafe extern "C" fn() -> u32>(sym.as_bytes()) } {
            let mask = unsafe { f() };
            c.arg_kinds = (0..c.arity)
                .map(|i| if mask & (1u32 << i) != 0 { ArgKind::Handle } else { ArgKind::Scalar })
                .collect();
        }
    }
}

pub fn classify_arg_kinds_from_path(path: &std::path::Path, calls: &mut [CrateCall]) {
    if let Ok(lib) = unsafe { libloading::Library::new(path) } {
        classify_arg_kinds(calls, &lib);
    }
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

pub fn crate_aliases(stmts: &[Stmt]) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for s in stmts {
        if let Stmt::Use(segs, false, alias) = s
            && segs.first().map(|s| s.as_str()) == Some("crate") && segs.len() >= 2
        {
            let bound = alias.clone().unwrap_or_else(|| segs[segs.len() - 1].clone());
            out.insert(bound, segs.clone());
        }
    }
    out
}

pub fn resolve_crate_aliases(stmts: &mut [Stmt]) {
    let aliases = crate_aliases(stmts);
    if aliases.is_empty() {
        return;
    }
    for s in stmts.iter_mut() {
        rewrite_stmt(s, &aliases);
    }
}

type Aliases = HashMap<String, Vec<String>>;

fn expand_head(segments: &[String], aliases: &Aliases) -> Option<Vec<String>> {
    let head = segments.first()?;
    if head == "crate" {
        return None;
    }
    let alias = aliases.get(head)?;
    let mut out = alias.clone();
    out.extend_from_slice(&segments[1..]);
    Some(out)
}

fn rewrite_stmt(s: &mut Stmt, aliases: &Aliases) {
    match s {
        Stmt::Let(_, _, e)
        | Stmt::Assign(_, e)
        | Stmt::Return(e)
        | Stmt::ExprStmt(e)
        | Stmt::CellAssign { value: e, .. } => rewrite_expr(e, aliases),
        Stmt::PathAssign(t, e) => {
            rewrite_expr(t, aliases);
            rewrite_expr(e, aliases);
        }
        Stmt::While(c, b) => {
            rewrite_expr(c, aliases);
            b.iter_mut().for_each(|s| rewrite_stmt(s, aliases));
        }
        Stmt::IfElse(c, t, e) => {
            rewrite_expr(c, aliases);
            t.iter_mut().for_each(|s| rewrite_stmt(s, aliases));
            if let Some(e) = e {
                e.iter_mut().for_each(|s| rewrite_stmt(s, aliases));
            }
        }
        Stmt::ForLoop(_, it, b) => {
            rewrite_expr(it, aliases);
            b.iter_mut().for_each(|s| rewrite_stmt(s, aliases));
        }
        Stmt::FnDef { body, .. } => body.iter_mut().for_each(|s| rewrite_stmt(s, aliases)),
        Stmt::ImplBlock { methods, .. } => {
            methods.iter_mut().for_each(|s| rewrite_stmt(s, aliases))
        }
        Stmt::Use(..) | Stmt::SolveDef { .. } | Stmt::TraitDef { .. } | Stmt::StructDef { .. } => {}
    }
}

fn rewrite_expr(e: &mut Expr, aliases: &Aliases) {
    match e {
        Expr::Lambda(def) => {
            std::rc::Rc::make_mut(def)
                .body
                .iter_mut()
                .for_each(|s| rewrite_stmt(s, aliases));
        }
        Expr::StaticCall(base, member, args) => {
            args.iter_mut().for_each(|a| rewrite_expr(a, aliases));
            if let Some(segments) = expand_head(&[base.clone(), member.clone()], aliases) {
                *e = Expr::Path { segments, args: Some(std::mem::take(args)) };
            }
        }
        Expr::Call(name, args) => {
            args.iter_mut().for_each(|a| rewrite_expr(a, aliases));
            if let Some(segments) = expand_head(std::slice::from_ref(name), aliases) {
                *e = Expr::Path { segments, args: Some(std::mem::take(args)) };
            }
        }
        Expr::Path { segments, args } => {
            if let Some(a) = args {
                a.iter_mut().for_each(|x| rewrite_expr(x, aliases));
            }
            if args.is_some() && let Some(expanded) = expand_head(segments, aliases) {
                *segments = expanded;
            }
        }
        Expr::MethodCall(recv, _, args) => {
            rewrite_expr(recv, aliases);
            args.iter_mut().for_each(|a| rewrite_expr(a, aliases));
        }
        Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
            rewrite_expr(a, aliases);
            rewrite_expr(b, aliases);
        }
        Expr::UnaryOp(_, a) | Expr::IsCheck(a, _) | Expr::Field(a, _) => rewrite_expr(a, aliases),
        Expr::Array(xs) => xs.iter_mut().for_each(|x| rewrite_expr(x, aliases)),
        Expr::Struct(fs) => fs.iter_mut().for_each(|(_, v)| rewrite_expr(v, aliases)),
        Expr::Num(_)
        | Expr::BigInt(_)
        | Expr::Rational(_)
        | Expr::Spice(_, _)
        | Expr::Str(_)
        | Expr::Bool(_)
        | Expr::Ident(_)
        | Expr::Qualified(_, _)
        | Expr::CellRef { .. }
        | Expr::SolveMacro { .. } => {}
    }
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

pub fn mangle_type_name(type_name: &str) -> String {
    let mut s = String::from("acord");
    for seg in type_name.split("::") {
        s.push_str("__");
        s.push_str(&seg.replace('-', "_"));
    }
    s
}

pub fn collect_method_wrappers(
    stmts: &[Stmt],
    rettypes: &HashMap<String, String>,
) -> Vec<CrateCall> {
    let mut ctx = MethodCollect { vars: HashMap::new(), rettypes, out: Vec::new(), seen: HashSet::new() };
    ctx.walk_stmts(stmts);
    ctx.out
}

struct MethodCollect<'a> {
    vars: HashMap<String, (Vec<String>, String)>,
    rettypes: &'a HashMap<String, String>,
    out: Vec<CrateCall>,
    seen: HashSet<String>,
}

impl MethodCollect<'_> {
    fn foreign_type(&self, e: &Expr) -> Option<(Vec<String>, String)> {
        match e {
            Expr::Ident(v) => self.vars.get(v).cloned(),
            Expr::Path { segments, args: Some(_) }
                if segments.first().map(|s| s.as_str()) == Some("crate") && segments.len() >= 3 =>
            {
                let rest = &segments[1..];
                let ty_segs = rest[..rest.len() - 1].to_vec();
                let type_name = self.rettypes.get(&mangle(rest))?.clone();
                Some((ty_segs, type_name))
            }
            _ => None,
        }
    }

    fn emit(&mut self, ty_segs: &[String], type_name: &str, member: &str, nargs: usize, kind: Member) {
        let mangled = format!("{}__{}", mangle_type_name(type_name), member);
        if !self.seen.insert(mangled.clone()) {
            return;
        }
        let mut arg_kinds = vec![ArgKind::HandleRef];
        arg_kinds.extend(std::iter::repeat_n(ArgKind::Scalar, nargs));
        self.out.push(CrateCall {
            mangled,
            rust_path: format!("{}::{}", ty_segs.join("::"), member),
            arity: 1 + nargs,
            arg_kinds,
            member: kind,
        });
    }

    fn walk_stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            match s {
                Stmt::Let(name, None, e) => {
                    self.walk_expr(e);
                    if let Some(ty) = self.foreign_type(e) {
                        self.vars.insert(name.clone(), ty);
                    }
                }
                Stmt::Let(_, _, e) | Stmt::Assign(_, e) | Stmt::Return(e) | Stmt::ExprStmt(e) => {
                    self.walk_expr(e)
                }
                Stmt::While(c, b) => {
                    self.walk_expr(c);
                    self.walk_stmts(b);
                }
                Stmt::IfElse(c, t, e) => {
                    self.walk_expr(c);
                    self.walk_stmts(t);
                    if let Some(e) = e {
                        self.walk_stmts(e);
                    }
                }
                Stmt::ForLoop(_, it, b) => {
                    self.walk_expr(it);
                    self.walk_stmts(b);
                }
                Stmt::FnDef { body, .. } => self.walk_stmts(body),
                _ => {}
            }
        }
    }

    fn walk_expr(&mut self, e: &Expr) {
        match e {
            Expr::MethodCall(recv, method, args) => {
                self.walk_expr(recv);
                for a in args {
                    self.walk_expr(a);
                }
                if let Some((segs, tn)) = self.foreign_type(recv) {
                    self.emit(&segs, &tn, method, args.len(), Member::Method);
                }
            }
            Expr::Field(recv, field) => {
                self.walk_expr(recv);
                if let Some((segs, tn)) = self.foreign_type(recv) {
                    self.emit(&segs, &tn, field, 0, Member::Field);
                }
            }
            Expr::Path { args: Some(args), .. } => args.iter().for_each(|a| self.walk_expr(a)),
            Expr::Call(_, args) => args.iter().for_each(|a| self.walk_expr(a)),
            Expr::BinOp(_, a, b) | Expr::Index(a, b) | Expr::Range(a, b) | Expr::ComplexPair(a, b) => {
                self.walk_expr(a);
                self.walk_expr(b);
            }
            Expr::UnaryOp(_, a) | Expr::IsCheck(a, _) => self.walk_expr(a),
            Expr::Array(xs) => xs.iter().for_each(|x| self.walk_expr(x)),
            Expr::Struct(fs) => fs.iter().for_each(|(_, v)| self.walk_expr(v)),
            _ => {}
        }
    }
}

pub fn crate_deps(stmts: &[Stmt]) -> Vec<String> {
    let mut out = Vec::new();
    for s in stmts {
        if let Stmt::Use(segs, _, _) = s
            && segs.first().map(|s| s.as_str()) == Some("crate") && segs.len() >= 2
            && !out.contains(&segs[1])
        {
            out.push(segs[1].clone());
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

pub fn emit_probe_shim(calls: &[CrateCall]) -> String {
    let mut out = String::from(ABI_PRELUDE);
    out.push('\n');
    for c in calls {
        out.push_str(&emit_kind_probe(c));
        out.push('\n');
        out.push_str(&emit_argkinds_probe(c));
        out.push('\n');
        out.push_str(&emit_rettypename_probe(c));
        out.push('\n');
    }
    out
}

fn emit_rettypename_probe(c: &CrateCall) -> String {
    let (generics, fn_params) = probe_generics(c.arity);
    format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}__rettypename(out: *mut Abi) {{\n    fn probe_ty<{generics}>(_: fn({fn_params}) -> O) -> &'static str {{ std::any::type_name::<O>() }}\n    let ty = probe_ty({path});\n    unsafe {{ std::ptr::write(out, Abi {{ tag: 3, num: f64::NAN, ptr: ty.as_ptr(), len: ty.len(), handle: 0 }}); }}\n}}\n",
        mangled = c.mangled,
        generics = generics,
        fn_params = fn_params,
        path = c.rust_path,
    )
}

#[repr(C)]
struct ProbeAbi {
    tag: u8,
    num: f64,
    ptr: *const u8,
    len: usize,
    handle: u64,
}

pub fn query_rettypenames(calls: &[CrateCall], lib: &libloading::Library) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for c in calls {
        let sym = format!("{}__rettypename", c.mangled);
        if let Ok(f) = unsafe { lib.get::<unsafe extern "C" fn(*mut ProbeAbi)>(sym.as_bytes()) } {
            let mut a =
                ProbeAbi { tag: 0, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 };
            unsafe { f(&mut a) };
            if !a.ptr.is_null() && a.len > 0 {
                let bytes = unsafe { std::slice::from_raw_parts(a.ptr, a.len) };
                out.insert(c.mangled.clone(), String::from_utf8_lossy(bytes).into_owned());
            }
        }
    }
    out
}

pub fn query_rettypenames_from_path(path: &std::path::Path, calls: &[CrateCall]) -> HashMap<String, String> {
    match unsafe { libloading::Library::new(path) } {
        Ok(lib) => query_rettypenames(calls, &lib),
        Err(_) => HashMap::new(),
    }
}

fn probe_generics(arity: usize) -> (String, String) {
    let type_params: Vec<String> = (0..arity).map(|i| format!("A{i}")).collect();
    let fn_params = type_params.join(", ");
    let generics = if arity > 0 { format!("{fn_params}, O") } else { "O".to_string() };
    (generics, fn_params)
}

fn emit_kind_probe(c: &CrateCall) -> String {
    let (generics, fn_params) = probe_generics(c.arity);
    format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}__kind() -> u8 {{\n    fn probe_ty<{generics}>(_: fn({fn_params}) -> O) -> Probe<O> {{\n        Probe(std::marker::PhantomData)\n    }}\n    (&probe_ty({path})).tag()\n}}\n",
        mangled = c.mangled,
        generics = generics,
        fn_params = fn_params,
        path = c.rust_path,
    )
}

fn emit_argkinds_probe(c: &CrateCall) -> String {
    if c.arity == 0 {
        return format!("#[no_mangle]\npub extern \"C\" fn {}__argkinds() -> u32 {{ 0 }}\n", c.mangled);
    }
    let (generics, fn_params) = probe_generics(c.arity);
    let mut body = String::new();
    for i in 0..c.arity {
        body.push_str(&format!(
            "    fn pa{i}<{generics}>(_: fn({fn_params}) -> O) -> Probe<A{i}> {{ Probe(std::marker::PhantomData) }}\n    if (&pa{i}({path})).tag() == 4 {{ mask |= 1u32 << {i}; }}\n",
            i = i,
            generics = generics,
            fn_params = fn_params,
            path = c.rust_path,
        ));
    }
    format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}__argkinds() -> u32 {{\n    let mut mask = 0u32;\n{body}    mask\n}}\n",
        mangled = c.mangled,
        body = body,
    )
}

fn emit_wrapper(c: &CrateCall) -> String {
    let has_ref = c.arg_kinds.iter().any(|k| matches!(k, ArgKind::HandleRef));
    let inner = if has_ref { emit_wrapper_byref(c) } else { emit_wrapper_flat(c) };
    let wrapper = format!(
        "#[no_mangle]\npub extern \"C\" fn {mangled}(out: *mut Abi, args: *const Abi, n: usize) {{\n    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{\n{inner}    }}))\n    .unwrap_or_else(|_| Abi::void());\n    unsafe {{ std::ptr::write(out, r); }}\n}}\n",
        mangled = c.mangled,
        inner = inner,
    );
    match c.member {
        Member::Path => format!("{wrapper}\n{}", emit_kind_probe(c)),
        _ => wrapper,
    }
}

fn emit_wrapper_flat(c: &CrateCall) -> String {
    let call_args: Vec<String> = c
        .arg_kinds
        .iter()
        .enumerate()
        .map(|(i, k)| match k {
            ArgKind::Scalar => format!("FromAbi::from_abi(&s[{i}])"),
            ArgKind::Handle => format!("acord_obj_take(s[{i}].handle)"),
            ArgKind::HandleRef => unreachable!("by-ref handled by emit_wrapper_byref"),
        })
        .collect();
    let bind = if c.arity > 0 {
        "        let s = unsafe { std::slice::from_raw_parts(args, n) };\n".to_string()
    } else {
        "        let _ = (args, n);\n".to_string()
    };
    format!(
        "{bind}        (&Wrap({path}({args}))).to_abi()\n",
        bind = bind,
        path = c.rust_path,
        args = call_args.join(", "),
    )
}

fn recv_type(rust_path: &str) -> &str {
    rust_path.rsplit_once("::").map(|(ty, _)| ty).unwrap_or(rust_path)
}

fn member_name(rust_path: &str) -> &str {
    rust_path.rsplit_once("::").map(|(_, m)| m).unwrap_or(rust_path)
}

fn emit_wrapper_byref(c: &CrateCall) -> String {
    let mut pre = String::from("        let s = unsafe { std::slice::from_raw_parts(args, n) };\n");
    for (i, k) in c.arg_kinds.iter().enumerate() {
        if matches!(k, ArgKind::Handle) {
            pre.push_str(&format!("        let __hv{i} = acord_obj_take(s[{i}].handle);\n"));
        }
    }
    let call_args: Vec<String> = c
        .arg_kinds
        .iter()
        .enumerate()
        .skip(1)
        .map(|(i, k)| match k {
            ArgKind::Scalar => format!("FromAbi::from_abi(&s[{i}])"),
            ArgKind::Handle => format!("__hv{i}"),
            ArgKind::HandleRef => {
                format!("__b[s[{i}].handle as usize].as_ref().unwrap().0.downcast_ref().unwrap()")
            }
        })
        .collect();
    let recv = format!(
        "__b[s[0].handle as usize].as_ref().unwrap().0.downcast_ref::<{ty}>().unwrap().clone()",
        ty = recv_type(&c.rust_path),
    );
    let target = match c.member {
        Member::Field => format!("({recv}).{member}", member = member_name(&c.rust_path)),
        _ => format!(
            "({recv}).{member}({args})",
            member = member_name(&c.rust_path),
            args = call_args.join(", "),
        ),
    };
    format!(
        "{pre}        OBJECTS.with(|__t| {{\n            let __b = __t.borrow();\n            (&Wrap({target})).to_abi()\n        }})\n",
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
        arg_kinds: vec![ArgKind::Scalar; args.len()],
        member: Member::Path,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "compiles the shim prelude with rustc to prove scalar->tag1 / object->tag4 / kind-probe; run with --ignored"]
    fn prelude_autoref_dispatches_scalar_and_handle() {
        let harness = format!(
            "{ABI_PRELUDE}\n\n#[derive(Clone)]\nstruct Obj(u32);\nfn mk_f64() -> f64 {{ 3.5 }}\nfn mk_obj() -> Obj {{ Obj(7) }}\nfn probe_ty<O>(_: fn() -> O) -> Probe<O> {{ Probe(std::marker::PhantomData) }}\nfn main() {{\n    assert_eq!((&Wrap(mk_f64())).to_abi().tag, 1);\n    assert_eq!((&Wrap(mk_f64())).to_abi().num, 3.5);\n    let h = (&Wrap(mk_obj())).to_abi();\n    assert_eq!(h.tag, 4);\n    assert_eq!((&probe_ty(mk_f64)).tag(), 1);\n    assert_eq!((&probe_ty(mk_obj)).tag(), 4);\n    println!(\"SHIM_HANDLE_OK\");\n}}\n"
        );
        let dir = std::env::temp_dir().join(format!("acord-prelude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("h.rs");
        std::fs::write(&src, harness).unwrap();
        let bin = dir.join("h");
        let build = std::process::Command::new("rustc")
            .args(["--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&bin)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(
            build.status.success(),
            "prelude failed to compile:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = std::process::Command::new(&bin).output().unwrap();
        assert!(run.status.success(), "harness run failed");
        assert!(String::from_utf8_lossy(&run.stdout).contains("SHIM_HANDLE_OK"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn handle_arg_emits_obj_take_not_from_abi() {
        let call = CrateCall {
            mangled: "acord__glam__Vec3__dot".into(),
            rust_path: "glam::Vec3::dot".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Handle, ArgKind::Handle],
            member: Member::Path,
        };
        let shim = emit_shim(std::slice::from_ref(&call));
        assert!(shim.contains("acord_obj_take(s[0].handle)"), "{shim}");
        assert!(shim.contains("acord_obj_take(s[1].handle)"), "{shim}");
        assert!(shim.contains("glam::Vec3::dot("), "{shim}");
        assert!(!shim.contains("FromAbi::from_abi"), "handle args must not read from_abi: {shim}");
    }

    #[test]
    fn scalar_args_still_emit_from_abi() {
        let call = CrateCall {
            mangled: "acord__libm__sin".into(),
            rust_path: "libm::sin".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            member: Member::Path,
        };
        let shim = emit_shim(std::slice::from_ref(&call));
        assert!(shim.contains("FromAbi::from_abi(&s[0])"), "{shim}");
        assert!(!shim.contains("acord_obj_take(s["), "scalar wrapper must not extract a handle: {shim}");
    }

    fn calls_of(src: &str) -> Vec<CrateCall> {
        let mut stmts = acord_core::interp::parse_program(src).unwrap();
        resolve_crate_aliases(&mut stmts);
        collect_crate_calls(&stmts)
    }

    #[test]
    fn a_used_type_name_collects_as_its_full_crate_path() {
        let calls = calls_of("use crate::glam::Vec3\nfn f(x) {\n    return Vec3::splat(x)\n}");
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].mangled, "acord__glam__Vec3__splat");
        assert_eq!(calls[0].rust_path, "glam::Vec3::splat");
    }

    #[test]
    fn a_used_crate_name_collects_a_path_rooted_at_it() {
        let calls = calls_of("use crate::glam\nfn f(x) {\n    return glam::Vec3::splat(x)\n}");
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].rust_path, "glam::Vec3::splat");
    }

    #[test]
    fn a_used_function_name_collects_as_a_bare_call() {
        let calls = calls_of("use crate::libm::expm1\nfn f(x) {\n    return expm1(x)\n}");
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].mangled, "acord__libm__expm1");
        assert_eq!(calls[0].rust_path, "libm::expm1");
        assert_eq!(calls[0].arity, 1);
    }

    #[test]
    fn the_full_path_still_collects_unchanged() {
        let calls = calls_of("use crate::glam\nfn f(x) {\n    return crate::glam::Vec3::splat(x)\n}");
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert_eq!(calls[0].rust_path, "glam::Vec3::splat");
    }

    #[test]
    fn an_unused_name_is_left_alone() {
        let calls = calls_of("fn f(x) {\n    return Vec3::splat(x)\n}");
        assert!(calls.is_empty(), "{calls:?}");
    }

    #[test]
    fn aliases_resolve_inside_nested_expressions_and_bodies() {
        let src = "use crate::glam::Vec3\nfn f(x) {\n    let a = [Vec3::splat(x)]\n    for i in 0..2 {\n        a = push(a, Vec3::splat(i))\n    }\n    return Vec3::dot(a[0], a[1])\n}";
        let calls = calls_of(src);
        let names: HashSet<&str> = calls.iter().map(|c| c.rust_path.as_str()).collect();
        assert!(names.contains("glam::Vec3::splat"), "{calls:?}");
        assert!(names.contains("glam::Vec3::dot"), "{calls:?}");
    }

    #[test]
    fn a_sugared_receiver_still_collects_its_method_wrapper() {
        let mut stmts = acord_core::interp::parse_program(
            "use crate::glam::Vec3\nfn f(x) {\n    let v = Vec3::splat(x)\n    return v.length()\n}",
        )
        .unwrap();
        resolve_crate_aliases(&mut stmts);
        let mut rettypes = HashMap::new();
        rettypes.insert("acord__glam__Vec3__splat".to_string(), "glam::Vec3".to_string());
        let wrappers = collect_method_wrappers(&stmts, &rettypes);
        assert_eq!(wrappers.len(), 1, "{wrappers:?}");
        assert_eq!(wrappers[0].mangled, "acord__glam__Vec3__length");
    }

    #[test]
    fn deps_come_from_the_use_line_whatever_its_depth() {
        let stmts = acord_core::interp::parse_program("use crate::glam::Vec3\nuse crate::libm").unwrap();
        assert_eq!(crate_deps(&stmts), vec!["glam".to_string(), "libm".to_string()]);
    }

    #[test]
    fn collects_method_wrappers_named_from_the_type_name() {
        let src = "use crate::glam\nfn f(x) {\n    let v = crate::glam::Vec3::splat(x)\n    return v.length()\n}";
        let stmts = acord_core::interp::parse_program(src).unwrap();
        let mut rettypes = HashMap::new();
        rettypes.insert("acord__glam__Vec3__splat".to_string(), "glam::Vec3".to_string());
        let wrappers = collect_method_wrappers(&stmts, &rettypes);
        assert_eq!(wrappers.len(), 1, "{wrappers:?}");
        let w = &wrappers[0];
        assert_eq!(w.mangled, "acord__glam__Vec3__length");
        assert_eq!(w.rust_path, "glam::Vec3::length");
        assert_eq!(w.arg_kinds, vec![ArgKind::HandleRef]);
    }

    #[test]
    fn collects_inline_receiver_method_and_field() {
        let src = "use crate::glam\nfn f(x) {\n    let a = crate::glam::Vec3::splat(x).length()\n    let p = crate::glam::Vec3::splat(x)\n    return p.x\n}";
        let stmts = acord_core::interp::parse_program(src).unwrap();
        let mut rettypes = HashMap::new();
        rettypes.insert("acord__glam__Vec3__splat".to_string(), "glam::Vec3".to_string());
        let wrappers = collect_method_wrappers(&stmts, &rettypes);
        let names: std::collections::HashSet<&str> = wrappers.iter().map(|w| w.mangled.as_str()).collect();
        assert!(names.contains("acord__glam__Vec3__length"), "{wrappers:?}");
        assert!(names.contains("acord__glam__Vec3__x"), "{wrappers:?}");
    }

    #[test]
    fn method_on_untracked_receiver_is_ignored() {
        let src = "fn f(x) {\n    return x.length()\n}";
        let stmts = acord_core::interp::parse_program(src).unwrap();
        let wrappers = collect_method_wrappers(&stmts, &HashMap::new());
        assert!(wrappers.is_empty(), "{wrappers:?}");
    }

    #[test]
    fn a_member_is_reached_through_the_receiver_so_rust_picks_self_or_ref_self() {
        let length = CrateCall {
            mangled: "acord__glam__Vec3__length".into(),
            rust_path: "glam::Vec3::length".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            member: Member::Method,
        };
        let shim = emit_shim(std::slice::from_ref(&length));
        assert!(shim.contains("downcast_ref::<glam::Vec3>()"), "receiver needs an explicit type: {shim}");
        assert!(shim.contains(".clone()).length()"), "method must be called on the receiver: {shim}");
        assert!(
            !shim.contains("glam::Vec3::length("),
            "a path call cannot satisfy a by-value `self` receiver: {shim}"
        );
    }

    #[test]
    fn a_field_wrapper_reads_the_field_instead_of_calling_it() {
        let x = CrateCall {
            mangled: "acord__glam__Vec3__x".into(),
            rust_path: "glam::Vec3::x".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            member: Member::Field,
        };
        let shim = emit_shim(std::slice::from_ref(&x));
        assert!(shim.contains(".clone()).x)"), "a field is read, never called: {shim}");
        assert!(!shim.contains(".x()"), "a field must not be emitted as a call: {shim}");
    }

    #[test]
    #[ignore = "rustc-compiles a by-value `self` method and a public field and proves both cross; run with --ignored"]
    fn by_value_receiver_and_field_both_work_against_rustc() {
        let area = CrateCall {
            mangled: "acord__shimlib__Rect__area".into(),
            rust_path: "Rect::area".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            member: Member::Method,
        };
        let w = CrateCall {
            mangled: "acord__shimlib__Rect__w".into(),
            rust_path: "Rect::w".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            member: Member::Field,
        };
        let make = CrateCall {
            mangled: "acord__shimlib__Rect__new".into(),
            rust_path: "Rect::new".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Scalar, ArgKind::Scalar],
            member: Member::Path,
        };
        let shim = emit_shim(&[make, area, w]);
        let lib_src = format!(
            "{shim}\n#[derive(Clone, Copy)]\npub struct Rect {{ pub w: f64, pub h: f64 }}\nimpl Rect {{\n    pub fn new(w: f64, h: f64) -> Rect {{ Rect {{ w, h }} }}\n    pub fn area(self) -> f64 {{ self.w * self.h }}\n}}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-byvalue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("lib.rs");
        std::fs::write(&src, lib_src).unwrap();
        let out_lib = dir.join(if cfg!(target_os = "macos") {
            "libshimlib.dylib"
        } else if cfg!(target_os = "windows") {
            "shimlib.dll"
        } else {
            "libshimlib.so"
        });
        let build = std::process::Command::new("rustc")
            .args(["--crate-name", "shimlib", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&out_lib)
            .env_remove("CARGO_TARGET_DIR")
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => { std::fs::remove_dir_all(&dir).ok(); return; }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = std::sync::Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut i = acord_core::interp::Interpreter::new();
        i.register_hook(std::rc::Rc::new(super::super::foreign_hook::ForeignHook::new(lib.clone())))
            .unwrap();
        i.exec("let r = crate::shimlib::Rect::new(3, 4)").unwrap();
        let a = i.eval("r.area()").unwrap();
        assert!(matches!(a, acord_core::interp::Value::Number(n) if (n - 12.0).abs() < 1e-9), "by-value method: {a:?}");
        let again = i.eval("r.area()").unwrap();
        assert!(matches!(again, acord_core::interp::Value::Number(n) if (n - 12.0).abs() < 1e-9), "receiver was consumed: {again:?}");
        let w = i.eval("r.w").unwrap();
        assert!(matches!(w, acord_core::interp::Value::Number(n) if (n - 3.0).abs() < 1e-9), "field read: {w:?}");

        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn byref_wrapper_uses_a_borrow_scope_not_obj_take() {
        let m = CrateCall {
            mangled: "acord__Mesh__measure".into(),
            rust_path: "Mesh::measure".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            member: Member::Method,
        };
        let shim = emit_shim(std::slice::from_ref(&m));
        assert!(shim.contains("OBJECTS.with(|__t|"), "by-ref must borrow the table: {shim}");
        assert!(shim.contains("downcast_ref::<Mesh>().unwrap()"), "{shim}");
        assert!(
            !shim.contains("acord_obj_take(s[0].handle)"),
            "a by-ref receiver must not be consumed: {shim}"
        );
    }

    #[test]
    #[ignore = "rustc-compiles a by-ref (&self) wrapper and proves the object survives a second call; run with --ignored"]
    fn byref_wrapper_borrows_and_object_survives_repeat_calls() {
        let m = CrateCall {
            mangled: "acord__Mesh__measure".into(),
            rust_path: "Mesh::measure".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            member: Member::Method,
        };
        let shim = emit_shim(std::slice::from_ref(&m));
        let harness = format!(
            "{shim}\nstruct Mesh {{ n: u64 }}\nimpl Mesh {{ fn measure(&self) -> f64 {{ self.n as f64 * 2.0 }} }}\nfn main() {{\n    let h = acord_obj_store(Box::new(Mesh {{ n: 5 }}), \"Mesh\");\n    let a = [Abi {{ tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h }}];\n    let mut out = Abi::void();\n    acord__Mesh__measure(&mut out, a.as_ptr(), 1);\n    assert_eq!(out.num, 10.0, \"first call\");\n    let mut out2 = Abi::void();\n    acord__Mesh__measure(&mut out2, a.as_ptr(), 1);\n    assert_eq!(out2.num, 10.0, \"object was consumed by the first call\");\n    println!(\"BYREF_OK\");\n}}\n"
        );
        let dir = std::env::temp_dir().join(format!("acord-byref-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("h.rs");
        std::fs::write(&src, harness).unwrap();
        let bin = dir.join("h");
        let build = std::process::Command::new("rustc")
            .args(["--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&bin)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(
            build.status.success(),
            "by-ref harness failed to compile:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = std::process::Command::new(&bin).output().unwrap();
        assert!(run.status.success(), "harness run failed: {}", String::from_utf8_lossy(&run.stderr));
        assert!(String::from_utf8_lossy(&run.stdout).contains("BYREF_OK"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn probe_shim_has_kind_and_argkinds_but_no_callable_wrapper() {
        let dot = CrateCall {
            mangled: "acord__glam__Vec3__dot".into(),
            rust_path: "glam::Vec3::dot".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Scalar, ArgKind::Scalar],
            member: Member::Path,
        };
        let probe = emit_probe_shim(std::slice::from_ref(&dot));
        assert!(probe.contains("acord__glam__Vec3__dot__kind"), "{probe}");
        assert!(probe.contains("acord__glam__Vec3__dot__argkinds"), "{probe}");
        assert!(probe.contains("mask |= 1u32 << 0"), "{probe}");
        assert!(probe.contains("mask |= 1u32 << 1"), "{probe}");
        assert!(!probe.contains("(&Wrap("), "probe shim must emit no callable wrappers: {probe}");
    }

    #[test]
    fn mixed_scalar_and_handle_args_emit_the_right_token_each() {
        let call = CrateCall {
            mangled: "acord__sim__scale".into(),
            rust_path: "sim::scale".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Handle, ArgKind::Scalar],
            member: Member::Path,
        };
        let shim = emit_shim(std::slice::from_ref(&call));
        assert!(shim.contains("acord_obj_take(s[0].handle)"), "{shim}");
        assert!(shim.contains("FromAbi::from_abi(&s[1])"), "{shim}");
    }

    #[test]
    #[ignore = "co-compiles a shim against glam and passes stored foreign objects back in as by-value args; run with --ignored"]
    fn foreign_object_by_value_argument_extracts_and_calls() {
        #[repr(C)]
        struct Abi {
            tag: u8,
            num: f64,
            ptr: *const u8,
            len: usize,
            handle: u64,
        }
        impl Abi {
            fn empty() -> Abi {
                Abi { tag: 0, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 }
            }
        }

        let splat = CrateCall {
            mangled: "acord__glam__Vec3__splat".into(),
            rust_path: "glam::Vec3::splat".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            member: Member::Path,
        };
        let dot = CrateCall {
            mangled: "acord__glam__Vec3__dot".into(),
            rust_path: "glam::Vec3::dot".into(),
            arity: 2,
            arg_kinds: vec![ArgKind::Handle, ArgKind::Handle],
            member: Member::Path,
        };
        let shim_src = emit_shim(&[splat, dot]);
        assert!(shim_src.contains("acord_obj_take(s[0].handle)"), "{shim_src}");

        let dir = std::env::temp_dir().join(format!("acord-argextract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"shim\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nglam = \"*\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("src").join("lib.rs"), &shim_src).unwrap();
        let build = std::process::Command::new("cargo")
            .args(["build", "--quiet"])
            .current_dir(&dir)
            .env_remove("CARGO_TARGET_DIR")
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(build.status.success(), "shim build failed:\n{}", String::from_utf8_lossy(&build.stderr));
        let lib_path = std::fs::read_dir(dir.join("target").join("debug"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().and_then(|x| x.to_str()).map(|x| matches!(x, "dylib" | "so" | "dll")).unwrap_or(false))
            .expect("no dylib");

        let lib = unsafe { libloading::Library::new(&lib_path) }.expect("load");
        unsafe {
            let splat_fn: libloading::Symbol<extern "C" fn(*mut Abi, *const Abi, usize)> =
                lib.get(b"acord__glam__Vec3__splat").unwrap();
            let dot_fn: libloading::Symbol<extern "C" fn(*mut Abi, *const Abi, usize)> =
                lib.get(b"acord__glam__Vec3__dot").unwrap();

            let store = |x: f64| {
                let a = Abi { tag: 1, num: x, ptr: std::ptr::null(), len: 0, handle: 0 };
                let mut out = Abi::empty();
                splat_fn(&mut out, &a, 1);
                assert_eq!(out.tag, 4, "splat should return a handle");
                out.handle
            };
            let h0 = store(2.0);
            let h1 = store(2.0);

            let args = [
                Abi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h0 },
                Abi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h1 },
            ];
            let mut out = Abi::empty();
            dot_fn(&mut out, args.as_ptr(), 2);
            assert!((out.num - 12.0).abs() < 1e-4, "dot(splat(2), splat(2)) = {} (want 12)", out.num);
        }
        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }
}
