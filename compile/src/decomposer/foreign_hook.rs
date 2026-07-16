use std::rc::Rc;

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

pub struct ForeignHook {
    lib: Rc<libloading::Library>,
}

impl ForeignHook {
    pub fn new(lib: Rc<libloading::Library>) -> Self {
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

    fn invoke(&self, symbol: &str, recv_id: u64, args: &[Value]) -> Option<Value> {
        let f = unsafe {
            self.lib
                .get::<unsafe extern "C" fn(*mut HookAbi, *const HookAbi, usize)>(symbol.as_bytes())
        }
        .ok()?;
        let mut abis: Vec<HookAbi> = Vec::with_capacity(1 + args.len());
        abis.push(HookAbi { tag: 4, num: f64::NAN, ptr: std::ptr::null(), len: 0, handle: recv_id });
        for a in args {
            abis.push(Self::marshal(a)?);
        }
        let mut out = HookAbi::empty();
        unsafe { f(&mut out, abis.as_ptr(), abis.len()) };
        self.decode(&out)
    }
}

impl InterpreterHook for ForeignHook {
    fn name(&self) -> &str {
        "acord_foreign"
    }

    fn extern_method_call(
        &self,
        _i: &mut Interpreter,
        h: &ExternHandle,
        method: &str,
        args: &[Value],
        _depth: u32,
    ) -> Option<Result<Value, String>> {
        self.invoke(&Self::symbol(&h.kind, method), h.id, args).map(Ok)
    }

    fn extern_field_get(&self, h: &ExternHandle, field: &str) -> Option<Value> {
        self.invoke(&Self::symbol(&h.kind, field), h.id, &[])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decomposer::crate_shim::{emit_shim, ArgKind, CrateCall};

    #[test]
    fn symbol_is_derived_from_kind_and_member() {
        assert_eq!(
            ForeignHook::symbol("glam::Vec3", "length"),
            "acord__glam__Vec3__length"
        );
        assert_eq!(ForeignHook::symbol("shimlib::Thing", "measure"), "acord__shimlib__Thing__measure");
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
        };
        let measure = CrateCall {
            mangled: "acord__shimlib__Thing__measure".into(),
            rust_path: "Thing::measure".into(),
            arity: 1,
            arg_kinds: vec![ArgKind::HandleRef],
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

        let lib = Rc::new(unsafe { libloading::Library::new(&out_lib) }.expect("load"));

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
}
