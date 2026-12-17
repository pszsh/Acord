use std::sync::Arc;

use acord_core::interp::{Extension, Interpreter, Kind, KindBuilder, Names, Object, Value};

#[repr(C)]
pub struct ForeignAbi {
    pub tag: u8,
    pub num: f64,
    pub ptr: *const u8,
    pub len: usize,
    pub handle: u64,
}

const _: () = {
    use super::crate_shim::{ABI_OFF_HANDLE, ABI_OFF_LEN, ABI_OFF_NUM, ABI_OFF_PTR, ABI_OFF_TAG, ABI_SIZE};
    use std::mem::{offset_of, size_of};
    assert!(size_of::<ForeignAbi>() == ABI_SIZE as usize);
    assert!(offset_of!(ForeignAbi, tag) == ABI_OFF_TAG as usize);
    assert!(offset_of!(ForeignAbi, num) == ABI_OFF_NUM as usize);
    assert!(offset_of!(ForeignAbi, ptr) == ABI_OFF_PTR as usize);
    assert!(offset_of!(ForeignAbi, len) == ABI_OFF_LEN as usize);
    assert!(offset_of!(ForeignAbi, handle) == ABI_OFF_HANDLE as usize);
};

impl ForeignAbi {
    pub fn empty() -> ForeignAbi {
        ForeignAbi { tag: 0, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 }
    }
    fn scalar(n: f64) -> ForeignAbi {
        ForeignAbi { tag: 1, num: n, ptr: std::ptr::null(), len: 0, handle: 0 }
    }
    fn handle(id: u64) -> ForeignAbi {
        ForeignAbi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: id }
    }
}

pub const FOREIGN: &str = "acord_foreign";

pub trait Symbols: Send + Sync {
    fn address(&self, name: &str) -> Option<*const u8>;
}

impl Symbols for libloading::Library {
    fn address(&self, name: &str) -> Option<*const u8> {
        unsafe { self.get::<*const u8>(name.as_bytes()) }.ok().map(|symbol| *symbol)
    }
}

pub struct Handle {
    pub id: u64,
    pub type_name: String,
}

pub fn handle_of(value: &Value) -> Option<u64> {
    match value {
        Value::Object(object) => object.borrow::<Handle>().map(|handle| handle.id),
        _ => None,
    }
}

#[derive(Clone)]
pub struct CrateLayer {
    lib: Arc<dyn Symbols>,
    wrappers: Arc<[String]>,
}

struct CratePaths {
    layer: CrateLayer,
    kind: Kind<Handle>,
}

impl Names for CratePaths {
    fn call_path(&self, _i: &mut Interpreter, segments: &[&str], args: &[Value], _depth: u32) -> Option<Result<Value, String>> {
        self.layer.call_path(&self.kind, segments, args)
    }
}

impl CrateLayer {
    pub fn new(lib: Arc<dyn Symbols>, wrappers: Arc<[String]>) -> Self {
        CrateLayer { lib, wrappers }
    }

    pub fn apply(&self, interp: &mut Interpreter) -> Result<(), String> {
        interp.extend(Extension::new(FOREIGN).names(CratePaths { layer: self.clone(), kind: self.kind() }))
    }

    pub fn kind(&self) -> Kind<Handle> {
        let fields = self.clone();
        let methods = self.clone();
        KindBuilder::<Handle>::new("crate")
            .any_field(move |object, field| {
                let read = fields.member(object, field, &[]).or_else(|| fields.field(object, field))?;
                Some(read.unwrap_or_else(Value::Error))
            })
            .any_method(move |_, object, method, args, _| methods.member(object, method, args))
            .display(|handle, _| Value::Str(format!("<{} #{}>", handle.type_name, handle.id)))
            .equal(|a, b| a.id == b.id)
            .build()
    }

    pub fn call_path(&self, kind: &Kind<Handle>, segments: &[&str], args: &[Value]) -> Option<Result<Value, String>> {
        let tail = crate_tail(segments)?;
        let (last, named) = tail.split_last()?;
        let symbol = match last.split_once("::<") {
            Some((name, typed)) => {
                let mut segments: Vec<String> = named.iter().map(|s| s.to_string()).collect();
                segments.push(name.to_string());
                let type_args = crate::crate_shim::in_shim(&top_level_types(typed.strip_suffix('>').unwrap_or(typed)));
                crate::crate_shim::mangle_with(&segments, &type_args)
            }
            None => path_symbol(tail),
        };
        self.invoke(kind, &symbol, None, args)
    }

    pub fn debug(&self, id: u64) -> Option<String> {
        let f = self.function::<unsafe extern "C" fn(u64, *mut ForeignAbi)>("acord__obj_debug")?;
        let mut out = ForeignAbi::empty();
        unsafe { f(id, &mut out) };
        (!out.ptr.is_null()).then(|| text(&out))
    }

    fn function<F: Copy>(&self, name: &str) -> Option<F> {
        let at = self.lib.address(name)?;
        Some(unsafe { std::mem::transmute_copy::<*const u8, F>(&at) })
    }

    fn member(&self, object: &Object, member: &str, args: &[Value]) -> Option<Result<Value, String>> {
        let kind = Kind::<Handle>::of(object)?;
        let (id, symbol) = {
            let handle = object.borrow::<Handle>()?;
            (handle.id, symbol(&handle.type_name, member))
        };
        self.invoke(&kind, &symbol, Some(id), args)
    }

    fn field(&self, object: &Object, name: &str) -> Option<Result<Value, String>> {
        let kind = Kind::<Handle>::of(object)?;
        let id = object.borrow::<Handle>()?.id;
        let f = self.function::<unsafe extern "C" fn(u64, *const u8, usize, *mut ForeignAbi)>("acord__obj_field")?;
        let mut out = ForeignAbi::empty();
        unsafe { f(id, name.as_ptr(), name.len(), &mut out) };
        match out.tag {
            0 => None,
            _ => self.decode(&kind, &out),
        }
    }

    fn typename(&self, id: u64) -> Option<String> {
        let f = self.function::<unsafe extern "C" fn(u64, *mut ForeignAbi)>("acord__obj_typename")?;
        let mut out = ForeignAbi::empty();
        unsafe { f(id, &mut out) };
        (!out.ptr.is_null() && out.len > 0).then(|| text(&out))
    }

    fn decode(&self, kind: &Kind<Handle>, out: &ForeignAbi) -> Option<Result<Value, String>> {
        Some(Ok(match out.tag {
            1 => Value::Number(out.num),
            2 => Value::Bool(out.num != 0.0),
            3 => Value::Str(text(out)),
            4 => {
                let type_name = self.typename(out.handle).unwrap_or_else(|| "crate".to_string());
                kind.make(Handle { id: out.handle, type_name })
            }
            6 => Value::Void,
            7 => {
                let parts: &[ForeignAbi] = match out.ptr.is_null() {
                    true => &[],
                    false => unsafe { std::slice::from_raw_parts(out.ptr as *const ForeignAbi, out.len) },
                };
                let mut items = Vec::with_capacity(parts.len());
                for part in parts {
                    match self.decode(kind, part)? {
                        Ok(item) => items.push(item),
                        Err(e) => return Some(Err(e)),
                    }
                }
                Value::Array(items)
            }
            8 => return Some(Err(text(out))),
            _ => return None,
        }))
    }

    fn invoke(&self, kind: &Kind<Handle>, symbol: &str, recv: Option<u64>, args: &[Value]) -> Option<Result<Value, String>> {
        if !self.wrappers.iter().any(|wrapper| wrapper == symbol) {
            return None;
        }
        let f = self.function::<unsafe extern "C" fn(*mut ForeignAbi, *const ForeignAbi, usize)>(symbol)?;
        let mut abis: Vec<ForeignAbi> = Vec::with_capacity(1 + args.len());
        abis.extend(recv.map(ForeignAbi::handle));
        let mut sequences: Vec<Vec<ForeignAbi>> = Vec::new();
        for a in args {
            abis.push(marshal_arg(a, &mut sequences)?);
        }
        let mut out = ForeignAbi::empty();
        unsafe { f(&mut out, abis.as_ptr(), abis.len()) };
        let decoded = self.decode(kind, &out);
        drop(sequences);
        decoded
    }
}

fn text(out: &ForeignAbi) -> String {
    match out.ptr.is_null() {
        true => String::new(),
        false => String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(out.ptr, out.len) }).into_owned(),
    }
}

fn symbol(kind: &str, member: &str) -> String {
    crate::crate_shim::method_symbol(kind, member)
}

fn marshal(v: &Value) -> Option<ForeignAbi> {
    Some(match v {
        Value::Number(n) => ForeignAbi::scalar(*n),
        Value::Bool(b) => ForeignAbi { tag: 2, num: if *b { 1.0 } else { 0.0 }, ptr: std::ptr::null(), len: 0, handle: 0 },
        Value::Object(_) => ForeignAbi::handle(handle_of(v)?),
        Value::Big(_) => {
            let whole = acord_core::interp::integer_of(v).filter(|n| (*n as f64) as i128 == *n)?;
            ForeignAbi::scalar(whole as f64)
        }
        _ => return None,
    })
}

fn marshal_arg(v: &Value, sequences: &mut Vec<Vec<ForeignAbi>>) -> Option<ForeignAbi> {
    match v {
        Value::Str(s) => Some(ForeignAbi { tag: 3, num: f64::NAN, ptr: s.as_ptr(), len: s.len(), handle: 0 }),
        Value::Array(items) => {
            let mut cells = Vec::with_capacity(items.len());
            for item in items {
                cells.push(marshal_arg(item, sequences)?);
            }
            let ptr = cells.as_ptr() as *const u8;
            let len = cells.len();
            sequences.push(cells);
            Some(ForeignAbi { tag: 7, num: f64::NAN, ptr, len, handle: 0 })
        }
        other => marshal(other),
    }
}

fn path_symbol(segments: &[&str]) -> String {
    let mut s = String::from("acord");
    for seg in segments {
        s.push_str("__");
        s.push_str(&seg.replace('-', "_"));
    }
    s
}

fn crate_tail<'a>(segments: &'a [&'a str]) -> Option<&'a [&'a str]> {
    if segments.first() != Some(&"crate") || segments.len() < 2 {
        return None;
    }
    Some(&segments[1..])
}

fn top_level_types(list: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for c in list.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut current).trim().to_string());
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    out.push(current.trim().to_string());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crate_shim::{emit_shim, wrapper_names, ArgKind, CrateCall, Member};

    #[test]
    fn symbol_is_derived_from_kind_and_member() {
        assert_eq!(
            symbol("glam::Vec3", "length"),
            "acord__glam__Vec3__length"
        );
        assert_eq!(symbol("shimlib::Thing", "measure"), "acord__shimlib__Thing__measure");
    }

    #[test]
    fn path_symbol_matches_the_collector_mangling() {
        assert_eq!(
            path_symbol(&["glam", "Vec3", "splat"]),
            crate::crate_shim::mangle(&[
                "glam".to_string(),
                "Vec3".to_string(),
                "splat".to_string()
            ])
        );
    }

    #[test]
    fn only_crate_rooted_paths_are_owned() {
        assert_eq!(crate_tail(&["crate", "glam", "Vec3"]), Some(&["glam", "Vec3"][..]));
        assert!(crate_tail(&["sitter", "guitar", "formations"]).is_none());
        assert!(crate_tail(&["crate"]).is_none());
        assert!(crate_tail(&[]).is_none());
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and routes a top-level crate::… call through the interpreter; run with --ignored"]
    fn free_function_call_routes_through_the_interpreter() {
        let double = CrateCall {
            mangled: "acord__shimlib__double".into(),
            rust_path: "double".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let shout = CrateCall {
            mangled: "acord__shimlib__shout".into(),
            rust_path: "shout".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let calls = [double, shout];
        let shim = emit_shim(&calls);
        let lib_src = format!(
            "{shim}\npub fn double(n: f64) -> f64 {{ n * 2.0 }}\npub fn shout(s: String) -> String {{ s.to_uppercase() }}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-pathcall-{}", std::process::id()));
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
        let build = crate::crate_shim::shim_rustc()
            .args(["--crate-name", "shimlib", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&out_lib)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut i = Interpreter::new();
        CrateLayer::new(lib.clone(), wrapper_names(&calls)).apply(&mut i).unwrap();

        let v = i.eval("crate::shimlib::double(21)").unwrap();
        assert!(matches!(v, Value::Number(n) if (n - 42.0).abs() < 1e-9), "full path: {v:?}");

        i.exec("use crate::shimlib::double").unwrap();
        let v = i.eval("double(4)").unwrap();
        assert!(matches!(v, Value::Number(n) if (n - 8.0).abs() < 1e-9), "sugared call: {v:?}");

        i.exec("use crate::shimlib").unwrap();
        let v = i.eval("shimlib::double(1.5)").unwrap();
        assert!(matches!(v, Value::Number(n) if (n - 3.0).abs() < 1e-9), "crate-name path: {v:?}");

        let v = i.eval("crate::shimlib::shout(\"hi\")").unwrap();
        assert!(matches!(v, Value::Str(ref s) if s == "HI"), "string argument: {v:?}");

        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and checks failures and sequences reach Cordial through the layer; run with --ignored"]
    fn failures_and_sequences_cross_the_layer() {
        let path_call = |name: &str| CrateCall {
            mangled: format!("acord__shimlib__{name}"),
            rust_path: name.to_string(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let calls = [path_call("checked"), path_call("strict"), path_call("total"), path_call("halves")];
        let shim = emit_shim(&calls);
        let lib_src = format!(
            "{shim}\npub fn checked(x: f64) -> Result<f64, String> {{\n    if x < 0.0 {{ Err(format!(\"negative {{x}}\")) }} else {{ Ok(x / 2.0) }}\n}}\npub fn strict(x: f64) -> f64 {{\n    if x < 0.0 {{ panic!(\"no root of {{x}}\") }}\n    x.sqrt()\n}}\npub fn total(xs: Vec<f64>) -> f64 {{ xs.iter().sum() }}\npub fn halves(x: f64) -> Vec<f64> {{ vec![x / 2.0, x / 2.0] }}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-hookfault-{}", std::process::id()));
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
        let build = crate::crate_shim::shim_rustc()
            .args(["--crate-name", "shimlib", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&out_lib)
            .output()
            .expect("rustc runs");
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut i = Interpreter::new();
        CrateLayer::new(lib.clone(), wrapper_names(&calls)).apply(&mut i).unwrap();
        let shown =|i: &mut Interpreter, src: &str| i.eval(src).map(|v| v.display()).map_err(|d| d.to_string());

        assert_eq!(shown(&mut i, "crate::shimlib::checked(5)"), Ok("2.5".to_string()), "Ok is the value");
        assert_eq!(
            shown(&mut i, "crate::shimlib::checked(-5)"),
            Err("\"negative -5\"".to_string()),
            "Err is a Cordial error carrying the crate's message"
        );
        assert_eq!(shown(&mut i, "crate::shimlib::strict(9)"), Ok("3".to_string()), "a returning call answers");
        assert_eq!(
            shown(&mut i, "crate::shimlib::strict(-9)"),
            Err("no root of -9".to_string()),
            "a panic is a Cordial error carrying the panic's message"
        );
        assert_eq!(shown(&mut i, "crate::shimlib::total([1, 2, 3])"), Ok("6".to_string()), "an array argument arrives whole");
        assert_eq!(shown(&mut i, "crate::shimlib::halves(3)"), Ok("[1.5, 1.5]".to_string()), "a Vec result comes back as an array");

        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib with a method wrapper and routes v.measure() through the layer; run with --ignored"]
    fn method_call_routes_through_the_layer() {
        #[repr(C)]
        struct A {
            tag: u8,
            num: f64,
            ptr: *const u8,
            len: usize,
            handle: u64,
        }

        let make = CrateCall {
            mangled: "acord__mk".into(),
            rust_path: "Thing::new".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let measure = CrateCall {
            mangled: "acord__shimlib__Thing__measure".into(),
            rust_path: "Thing::measure".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Method,
            fallible: false,
            receiver: None,
        };
        let calls = [make, measure];
        let shim = emit_shim(&calls);
        let lib_src = format!(
            "{shim}\n#[derive(Clone)]\npub struct Thing {{ n: u64 }}\nimpl Thing {{\n    pub fn new(n: f64) -> Thing {{ Thing {{ n: n as u64 }} }}\n    pub fn measure(&self) -> f64 {{ self.n as f64 * 2.0 }}\n}}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-hook-{}", std::process::id()));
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
        let build = crate::crate_shim::shim_rustc()
            .args(["--crate-name", "shimlib", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&out_lib)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));

        let id = unsafe {
            let mk: libloading::Symbol<unsafe extern "C" fn(*mut A, *const A, usize)> =
                lib.get(b"acord__mk").unwrap();
            let arg = A { tag: 1, num: 5.0, ptr: std::ptr::null(), len: 0, handle: 0 };
            let mut out = A { tag: 0, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 };
            mk(&mut out, &arg, 1);
            assert_eq!(out.tag, 4, "constructor should return a handle");
            out.handle
        };

        let layer = CrateLayer::new(lib.clone(), wrapper_names(&calls));
        let type_name = layer.typename(id).expect("typename");
        assert_eq!(type_name, "shimlib::Thing", "type_name of a crate-root type under --crate-name");

        let mut i = Interpreter::new();
        i.set_var("obj", layer.kind().make(Handle { id, type_name }));
        layer.apply(&mut i).unwrap();
        let r = i.eval("obj.measure()").unwrap();
        assert!(matches!(r, Value::Number(n) if (n - 10.0).abs() < 1e-9), "obj.measure() = {r:?}");

        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and checks objects keep their values across by-value calls and methods; run with --ignored"]
    fn an_object_passed_by_value_keeps_its_value_and_a_method_returns_an_object_of_its_own() {
        let path = |mangled: &str, rust_path: &str, arg_kinds: Vec<ArgKind>| CrateCall {
            mangled: mangled.into(),
            rust_path: rust_path.into(),
            arity: arg_kinds.len(),
            arg_kinds,
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let method = |name: &str| CrateCall {
            member: Member::Method,
            ..path(&format!("acord__shimlib__Thing__{name}"), &format!("Thing::{name}"), vec![ArgKind::HandleRef])
        };
        let calls = [
            path("acord__shimlib__Thing__new", "Thing::new", vec![ArgKind::Scalar]),
            path("acord__shimlib__consume", "consume", vec![ArgKind::Handle]),
            method("measure"),
            method("doubled"),
        ];
        let shim = emit_shim(&calls);
        let lib_src = format!(
            "{shim}\n#[derive(Clone)]\npub struct Thing {{ n: u64 }}\nimpl Thing {{\n    pub fn new(n: f64) -> Thing {{ Thing {{ n: n as u64 }} }}\n    pub fn measure(&self) -> f64 {{ self.n as f64 * 2.0 }}\n    pub fn doubled(&self) -> Thing {{ Thing {{ n: self.n * 2 }} }}\n}}\npub fn consume(t: Thing) -> f64 {{ t.n as f64 }}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-values-{}", std::process::id()));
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
        let build = crate::crate_shim::shim_rustc()
            .args(["--crate-name", "shimlib", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&out_lib)
            .output()
            .expect("rustc runs");
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut i = Interpreter::new();
        CrateLayer::new(lib.clone(), wrapper_names(&calls)).apply(&mut i).unwrap();
        i.exec("let a = crate::shimlib::Thing::new(1)").unwrap();
        let shown = |i: &mut Interpreter, src: &str| i.eval(src).map(|v| v.display()).map_err(|d| d.to_string());
        assert_eq!(shown(&mut i, "crate::shimlib::consume(a)"), Ok("1".to_string()));
        i.exec("let b = crate::shimlib::Thing::new(5)").unwrap();
        let answers = ["a.measure()", "b.measure()", "a.doubled().measure()"].map(|src| shown(&mut i, src));
        assert_eq!(answers, [Ok("2".to_string()), Ok("10".to_string()), Ok("4".to_string())]);

        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and checks the layer calls only the wrappers it was given; run with --ignored"]
    fn a_shim_export_that_is_not_a_wrapper_is_never_called_through_the_layer() {
        let make = CrateCall {
            mangled: "acord__shimlib__Thing__new".into(),
            rust_path: "Thing::new".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let measure = CrateCall {
            mangled: "acord__shimlib__Thing__measure".into(),
            rust_path: "Thing::measure".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Method,
            fallible: false,
            receiver: None,
        };
        let calls = [make, measure];
        let shim = emit_shim(&calls);
        let lib_src = format!(
            "{shim}\n#[derive(Clone)]\npub struct Thing {{ n: u64 }}\nimpl Thing {{\n    pub fn new(n: f64) -> Thing {{ Thing {{ n: n as u64 }} }}\n    pub fn measure(&self) -> f64 {{ self.n as f64 * 2.0 }}\n}}\n"
        );

        let dir = std::env::temp_dir().join(format!("acord-wrappers-{}", std::process::id()));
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
        let build = crate::crate_shim::shim_rustc()
            .args(["--crate-name", "shimlib", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&out_lib)
            .output()
            .expect("rustc runs");
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let lib = Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));
        let mut i = Interpreter::new();
        CrateLayer::new(lib.clone(), wrapper_names(&calls)).apply(&mut i).unwrap();
        let shown = |i: &mut Interpreter, src: &str| i.eval(src).map(|v| v.display()).map_err(|d| d.to_string());
        i.exec("let thing = crate::shimlib::Thing::new(5)").unwrap();
        assert_eq!(shown(&mut i, "thing.measure()"), Ok("10".to_string()));
        i.exec("use crate::obj_reset").unwrap();
        assert_eq!(shown(&mut i, "obj_reset()"), Err("call-on-path 'crate::obj_reset(...)' is not supported".to_string()));
        assert_eq!(shown(&mut i, "thing.measure()"), Ok("10".to_string()));

        drop(lib);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_layer_is_send_sync_and_clone() {
        fn require<T: Send + Sync + Clone>() {}
        require::<CrateLayer>();
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and applies the layer to an interpreter on a worker thread; run with --ignored"]
    fn a_cloned_layer_applies_on_a_worker_thread() {
        let double = CrateCall {
            mangled: "acord__shimlib__double".into(),
            rust_path: "double".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            arg_tags: Vec::new(),
            ret_tag: 0,
            member: Member::Path,
            fallible: false,
            receiver: None,
        };
        let calls = [double];
        let shim = emit_shim(&calls);
        let lib_src = format!("{shim}\npub fn double(n: f64) -> f64 {{ n * 2.0 }}\n");

        let dir = std::env::temp_dir().join(format!("acord-layer-{}", std::process::id()));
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
        let build = crate::crate_shim::shim_rustc()
            .args(["--crate-name", "shimlib", "--crate-type", "cdylib", "--edition", "2021", "-O"])
            .arg(&src)
            .arg("-o")
            .arg(&out_lib)
            .output();
        let build = match build {
            Ok(o) => o,
            Err(_) => {
                std::fs::remove_dir_all(&dir).ok();
                return;
            }
        };
        assert!(build.status.success(), "cdylib build failed:\n{}", String::from_utf8_lossy(&build.stderr));

        let layer = CrateLayer::new(Arc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load")), wrapper_names(&calls));
        let worker = layer.clone();
        // Value holds Rc and cannot leave the thread.
        let doubled = std::thread::spawn(move || {
            let mut i = Interpreter::new();
            worker.apply(&mut i).expect("a fresh interpreter takes the layer");
            match i.eval("crate::shimlib::double(21)").unwrap() {
                Value::Number(n) => n,
                other => panic!("worker call: {other:?}"),
            }
        })
        .join()
        .expect("worker thread");
        assert!((doubled - 42.0).abs() < 1e-9, "worker call: {doubled}");

        drop(layer);
        std::fs::remove_dir_all(&dir).ok();
    }
}
