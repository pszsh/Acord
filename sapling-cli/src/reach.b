```rust
fn typed_parts(target: &str) -> Vec<String> {
    let typed = turbofished(target);
    vec![typed.bare, typed.owner_args.join(" & "), typed.fn_args.join(" & ")]
}

fn flat_entries_of(signature: &str) -> Result<Vec<String>, String> {
    let signature: syn::Signature = syn::parse_str(signature).map_err(|e| e.to_string())?;
    let written = wrapper("acord__sapling__plot__f", &Found::plain("f".to_string(), signature))?;
    Ok(written.lines().filter(|line| line.contains("__flat(")).map(|line| line.trim().to_string()).collect())
}
```

seed called {
    make called("make shown(\"twice(2)\") when wanted.len()") when ["shown"]
    break called("make shown(\"twice(2)\") when twice(wanted)") when ["shown"]

    seed called {
        make called("fn helper(x) { x }\nhelper(crate::f(1))") when ["helper", "crate::f"]
        break called("fn helper(x) { x }\nhelper(crate::f)") when ["helper", "crate::f"]
    }

    seed called {
        make called("make largest::<Vec<i64>>([[1]]) when [1]") when ["largest::<Vec<i64>>"]
        break called("make largest::<Vec<i64>> when [1]") when ["largest::<Vec<i64>>"]
    }
}

seed turbofished {
    make typed_parts("ring::Ring::<HashMap<String, i64>>::with::<u8>") when ["ring::Ring::with", "HashMap<String, i64>", "u8"]
    break typed_parts("ring::Ring<HashMap<String, i64>>::with::<u8>") when ["ring::Ring::with", "HashMap<String, i64>", "u8"]

    seed turbofished {
        make typed_parts("<Cents as Display>::fmt") when ["<Cents as Display>::fmt", "", ""]
        break typed_parts("<Cents as Display>::<u8>::fmt") when ["<Cents as Display>::fmt", "", ""]
    }
}

seed wrapper as flat {
    make flat_entries_of("fn f(x: f64, n: u32) -> Result<i64, String>") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(f0: f64, f1: f64, err: *mut Abi) -> f64 {"]
    break flat_entries_of("fn f(x: f64, n: &str) -> Result<i64, String>") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(f0: f64, f1: f64, err: *mut Abi) -> f64 {"]

    seed wrapper as truths {
        make flat_entries_of("fn f(on: bool) -> bool") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(f0: f64, err: *mut Abi) -> f64 {"]
        break flat_entries_of("fn f(on: bool) -> Vec<u8>") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(f0: f64, err: *mut Abi) -> f64 {"]
    }

    seed wrapper as lists {
        make flat_entries_of("fn f(xs: &[f64]) -> f64") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(p0: *const f64, n0: usize, err: *mut Abi) -> f64 {"]
        break flat_entries_of("fn f(xs: Vec<String>) -> f64") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(p0: *const f64, n0: usize, err: *mut Abi) -> f64 {"]
    }

    seed wrapper as returned_lists {
        make flat_entries_of("fn f(n: i64) -> Vec<i64>") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(f0: f64, out_len: *mut usize, err: *mut Abi) -> *const u8 {"]
        break flat_entries_of("fn f(n: i64) -> Vec<String>") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(f0: f64, out_len: *mut usize, err: *mut Abi) -> *const u8 {"]
    }

    seed wrapper as objects {
        make flat_entries_of("fn f(kept: &Tally) -> Tally") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(o0: i64, err: *mut Abi) -> i64 {"]
        break flat_entries_of("fn f(kept: Option<Tally>) -> Tally") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(o0: i64, err: *mut Abi) -> i64 {"]
    }

    seed wrapper as text {
        make flat_entries_of("fn f(name: &str) -> String") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(p0: *const u8, n0: usize, out_len: *mut usize, err: *mut Abi) -> *const u8 {"]
        break flat_entries_of("fn f(names: Vec<String>) -> String") when ["pub extern \"C\" fn acord__sapling__plot__f__flat(p0: *const u8, n0: usize, out_len: *mut usize, err: *mut Abi) -> *const u8 {"]
    }
}
