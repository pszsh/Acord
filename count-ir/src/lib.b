```rust
pub struct Listed;

impl Callees for Listed {
    fn callee(&self, func: &Function, callee: FuncRef) -> Callee {
        let cranelift_codegen::ir::ExternalName::TestCase(name) = &func.dfg.ext_funcs[callee].name else {
            return Callee::Compiled;
        };
        let params = match String::from_utf8_lossy(name.raw()).as_ref() {
            "acord_settle" => vec![Param::State, Param::Fills(Bytes::Fixed(16))],
            "acord_resume" => vec![Param::State, Param::Value, Param::Reads(Bytes::Whole), Param::Fills(Bytes::Fixed(16))],
            "acord_arr_release" => vec![Param::Releases],
            "acord_arr_unshare8" => vec![Param::Unshares],
            "acord_arr_from_seq" => vec![Param::Reads(Bytes::Argument(1, 16)), Param::Value],
            _ => return Callee::Runtime(None),
        };
        Callee::Runtime(Some(Entry { params, vouches: None }))
    }
}

pub fn checked(text: &str) -> Result<(), Refusal> {
    let functions = cranelift_reader::parse_functions(text).expect("the test's CLIF parses");
    functions.iter().try_for_each(|func| check_function(func, &Listed))
}

pub fn accepted(text: &str) -> Result<(), String> {
    checked(text).map_err(|refusal| format!("refused, wanting it accepted: {refusal}"))
}
```
