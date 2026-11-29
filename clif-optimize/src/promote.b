```rust
fn stored_narrow_then_read(read: &str) -> String {
    format!(
        "function u0:0(i64) -> i64 {{\n    ss0 = explicit_slot 8\nblock0(v0: i64):\n    v1 = stack_addr.i64 ss0\n    istore32 notrap aligned v0, v1\n    v2 = {read} notrap aligned v1\n    return v2\n}}\n"
    )
}

fn defined_by(func: &Function, value: Value) -> Option<(Opcode, Value)> {
    let def = func.dfg.value_def(func.dfg.resolve_aliases(value)).inst()?;
    let arg = *func.dfg.inst_args(def).first()?;
    Some((func.dfg.insts[def].opcode(), func.dfg.resolve_aliases(arg)))
}

fn read_back(read: &str) -> Result<String, String> {
    let text = stored_narrow_then_read(read);
    let mut func = cranelift_reader::parse_functions(&text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    promote_stack_slots(&mut func);
    let entry = func.layout.entry_block().ok_or("the function has an entry block")?;
    let ret = func.layout.last_inst(entry).ok_or("the entry block returns")?;
    let returned = func.dfg.inst_args(ret)[0];
    let param = func.dfg.block_params(entry)[0];
    let chain = defined_by(&func, returned).and_then(|(outer, inner)| Some((outer, defined_by(&func, inner)?)));
    Ok(match chain {
        Some((outer, (inner, arg))) if arg == param => format!("{outer:?} of {inner:?} of the parameter"),
        Some((outer, (inner, arg))) => format!("{outer:?} of {inner:?} of {arg}"),
        None => "not two instructions deep".to_string(),
    })
}
```

seed promote_stack_slots {
    make read_back("sload32.i64") when "Sextend of Ireduce of the parameter"
    break read_back("load.i64") when "Sextend of Ireduce of the parameter"
}
