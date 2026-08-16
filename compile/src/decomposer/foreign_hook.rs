use std::rc::Rc;
use std::sync::Arc;

use acord_core::interp::{ExternHandle, Interpreter, InterpreterHook, Value};

#[repr(C)]
struct HookAbi {
    tag: u8,
    num: f64,
    ptr: *const u8,
    len: usize,
    handle: u64,
}

impl HookAbi {
    fn empty() -> HookAbi {
        HookAbi { tag: 0, num: 0.0, ptr: std::ptr::null(), len: 0, handle: 0 }
    }
    fn scalar(n: f64) -> HookAbi {
        HookAbi { tag: 1, num: n, ptr: std::ptr::null(), len: 0, handle: 0 }
    }
}

pub const FOREIGN_HOOK_NAME: &str = "acord_foreign";

pub struct ForeignHook {
    lib: Arc<libloading::Library>,
}

impl ForeignHook {
    pub fn new(lib: Arc<libloading::Library>) -> Self {
        ForeignHook { lib }
    }

    fn symbol(kind: &str, member: &str) -> String {
        let mut s = String::from("acord");
        for seg in kind.split("::") {
            s.push_str("__");
            s.push_str(&seg.replace('-', "_"));
        }
        s.push_str("__");
        s.push_str(member);
        s
    }

    fn marshal(v: &Value) -> Option<HookAbi> {
        Some(match v {
            Value::Number(n) => HookAbi::scalar(*n),
            Value::Bool(b) => HookAbi { tag: 2, num: if *b { 1.0 } else { 0.0 }, ptr: std::ptr::null(), len: 0, handle: 0 },
            Value::Extern(h) => HookAbi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: h.id },
            _ => return None,
        })
    }

    fn typename(&self, id: u64) -> Option<String> {
        let f = unsafe {
            self.lib.get::<unsafe extern "C" fn(u64, *mut HookAbi)>(b"acord__obj_typename")
        }
        .ok()?;
        let mut out = HookAbi::empty();
        unsafe { f(id, &mut out) };
        if out.ptr.is_null() || out.len == 0 {
            return None;
        }
        let bytes = unsafe { std::slice::from_raw_parts(out.ptr, out.len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    fn decode(&self, out: &HookAbi) -> Option<Value> {
        match out.tag {
            1 => out.num.is_finite().then(|| Value::Number(out.num)),
            2 => Some(Value::Bool(out.num != 0.0)),
            3 => {
                if out.ptr.is_null() {
                    return None;
                }
                let bytes = unsafe { std::slice::from_raw_parts(out.ptr, out.len) };
                Some(Value::Str(String::from_utf8_lossy(bytes).into_owned()))
            }
            4 => {
                let kind = self.typename(out.handle).unwrap_or_else(|| "crate".to_string());
                Some(Value::Extern(ExternHandle { kind, id: out.handle }))
            }
            _ => None,
        }
    }

    fn invoke(&self, symbol: &str, recv: Option<u64>, args: &[Value]) -> Option<Value> {
        let f = unsafe {
            self.lib
                .get::<unsafe extern "C" fn(*mut HookAbi, *const HookAbi, usize)>(symbol.as_bytes())
        }
        .ok()?;
        let mut abis: Vec<HookAbi> = Vec::with_capacity(1 + args.len());
        if let Some(id) = recv {
            abis.push(HookAbi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: id });
        }
        let mut buffers: Vec<Vec<f64>> = Vec::new();
        for a in args {
            abis.push(Self::marshal_arg(a, &mut buffers)?);
        }
        let mut out = HookAbi::empty();
        unsafe { f(&mut out, abis.as_ptr(), abis.len()) };
        let decoded = self.decode(&out);
        drop(buffers);
        decoded
    }

    fn marshal_arg(v: &Value, buffers: &mut Vec<Vec<f64>>) -> Option<HookAbi> {
        match v {
            Value::Str(s) => Some(HookAbi {
                tag: 3,
                num: f64::NAN,
                ptr: s.as_ptr(),
                len: s.len(),
                handle: 0,
            }),
            Value::Array(items) => {
                let nums: Option<Vec<f64>> = items
                    .iter()
                    .map(|i| match i {
                        Value::Number(n) => Some(*n),
                        _ => None,
                    })
                    .collect();
                buffers.push(nums?);
                let buf = buffers.last()?;
                Some(HookAbi {
                    tag: 5,
                    num: f64::NAN,
                    ptr: buf.as_ptr() as *const u8,
                    len: buf.len(),
                    handle: 0,
                })
            }
            other => Self::marshal(other),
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
}

impl InterpreterHook for ForeignHook {
    fn name(&self) -> &str {
        FOREIGN_HOOK_NAME
    }

    fn extern_method_call(
        &self,
        _i: &mut Interpreter,
        h: &ExternHandle,
        method: &str,
        args: &[Value],
        _depth: u32,
    ) -> Option<Result<Value, String>> {
        self.invoke(&Self::symbol(&h.kind, method), Some(h.id), args).map(Ok)
    }

    fn extern_field_get(&self, h: &ExternHandle, field: &str) -> Option<Value> {
        self.invoke(&Self::symbol(&h.kind, field), Some(h.id), &[])
    }

    fn call_path(
        &self,
        _i: &mut Interpreter,
        segments: &[&str],
        args: &[Value],
        _depth: u32,
    ) -> Option<Result<Value, String>> {
        let tail = Self::crate_tail(segments)?;
        self.invoke(&Self::path_symbol(tail), None, args).map(Ok)
    }
}

/// a loaded crate shim, movable across threads.
#[derive(Clone)]
pub struct CrateLayer {
    lib: Arc<libloading::Library>,
}

impl CrateLayer {
    pub fn new(lib: Arc<libloading::Library>) -> Self {
        CrateLayer { lib }
    }

    /// each thread keeps its own foreign object table.
    pub fn apply(&self, interp: &mut Interpreter) {
        let _ = interp.register_hook(Rc::new(ForeignHook::new(self.lib.clone())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decomposer::crate_shim::{emit_shim, ArgKind, CrateCall, Member};

    #[test]
    fn symbol_is_derived_from_kind_and_member() {
        assert_eq!(
            ForeignHook::symbol("glam::Vec3", "length"),
            "acord__glam__Vec3__length"
        );
        assert_eq!(ForeignHook::symbol("shimlib::Thing", "measure"), "acord__shimlib__Thing__measure");
    }

    #[test]
    fn path_symbol_matches_the_collector_mangling() {
        assert_eq!(
            ForeignHook::path_symbol(&["glam", "Vec3", "splat"]),
            crate::decomposer::crate_shim::mangle(&[
                "glam".to_string(),
                "Vec3".to_string(),
                "splat".to_string()
            ])
        );
    }

    #[test]
    fn only_crate_rooted_paths_are_owned() {
        assert_eq!(ForeignHook::crate_tail(&["crate", "glam", "Vec3"]), Some(&["glam", "Vec3"][..]));
        assert!(ForeignHook::crate_tail(&["sitter", "guitar", "formations"]).is_none());
        assert!(ForeignHook::crate_tail(&["crate"]).is_none());
        assert!(ForeignHook::crate_tail(&[]).is_none());
    }

    #[test]
    #[ignore = "rustc-compiles a cdylib and routes a top-level crate::… call through the interpreter; run with --ignored"]
    fn free_function_call_routes_through_the_interpreter() {
        let double = CrateCall {
            mangled: "acord__shimlib__double".into(),
            rust_path: "double".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            member: Member::Path,
        };
        let shout = CrateCall {
            mangled: "acord__shimlib__shout".into(),
            rust_path: "shout".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::Scalar],
            member: Member::Path,
        };
        let shim = emit_shim(&[double, shout]);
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
        let build = std::process::Command::new("rustc")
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
        i.register_hook(Rc::new(ForeignHook::new(lib.clone()))).unwrap();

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
    #[ignore = "rustc-compiles a cdylib with a method wrapper and routes v.measure() through the hook; run with --ignored"]
    fn method_call_routes_through_the_hook() {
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
            member: Member::Path,
        };
        let measure = CrateCall {
            mangled: "acord__shimlib__Thing__measure".into(),
            rust_path: "Thing::measure".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
            member: Member::Method,
        };
        let shim = emit_shim(&[make, measure]);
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
        let build = std::process::Command::new("rustc")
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

        let hook = ForeignHook::new(lib.clone());
        let kind = hook.typename(id).expect("typename");
        assert_eq!(kind, "shimlib::Thing", "type_name of a crate-root type under --crate-name");

        let mut i = Interpreter::new();
        i.register_hook(Rc::new(hook)).unwrap();
        i.set_var("obj", Value::Extern(ExternHandle { kind, id }));
        let r = i.eval("obj.measure()").unwrap();
        assert!(matches!(r, Value::Number(n) if (n - 10.0).abs() < 1e-9), "obj.measure() = {r:?}");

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
            member: Member::Path,
        };
        let shim = emit_shim(&[double]);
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
        let build = std::process::Command::new("rustc")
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

        let layer = CrateLayer::new(Arc::new(
            unsafe { libloading::Library::new(&out_lib) }.expect("load"),
        ));
        let worker = layer.clone();
        // Value holds Rc and cannot leave the thread.
        let doubled = std::thread::spawn(move || {
            let mut i = Interpreter::new();
            worker.apply(&mut i);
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
