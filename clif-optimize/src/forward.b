```rust
fn stored_twice_then_read(between: &str) -> String {
    format!(
        "function u0:0(i64, i64, i64) -> i64 {{\n    ss0 = explicit_slot 16\nblock0(v0: i64, v1: i64, v2: i64):\n    v3 = stack_addr.i64 ss0\n    store notrap aligned v0, v3\n    v4 = iconst.i64 8\n    v5 = iadd v3, v4\n    store notrap aligned v1, v5\n{between}    v6 = load.i64 notrap aligned v3\n    return v6\n}}\n"
    )
}

fn read_back_from(between: &str) -> Result<String, String> {
    let text = stored_twice_then_read(between);
    let mut func = cranelift_reader::parse_functions(&text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    forward_slot_values(&mut func);
    let entry = func.layout.entry_block().ok_or("the function has an entry block")?;
    let ret = func.layout.last_inst(entry).ok_or("the entry block returns")?;
    let returned = func.dfg.resolve_aliases(func.dfg.inst_args(ret)[0]);
    Ok(match returned == func.dfg.block_params(entry)[0] {
        true => "the first stored value".to_string(),
        false => format!("{returned}"),
    })
}

fn read_through_offsets(load: &str) -> Result<String, String> {
    let text = format!(
        "function u0:0(i64, i64) -> i64 {{\n    ss0 = explicit_slot 16\nblock0(v0: i64, v1: i64):\n    v3 = stack_addr.i64 ss0\n    store notrap aligned v0, v3\n    store notrap aligned v1, v3+8\n    v6 = load.i64 notrap aligned {load}\n    return v6\n}}\n"
    );
    let mut func = cranelift_reader::parse_functions(&text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    forward_slot_values(&mut func);
    let entry = func.layout.entry_block().ok_or("the function has an entry block")?;
    let ret = func.layout.last_inst(entry).ok_or("the entry block returns")?;
    let returned = func.dfg.resolve_aliases(func.dfg.inst_args(ret)[0]);
    let params = func.dfg.block_params(entry);
    Ok(match params.iter().position(|&p| p == returned) {
        Some(0) => "the value stored at 0".to_string(),
        Some(_) => "the value stored at 8".to_string(),
        None => "a load".to_string(),
    })
}
```

seed forward_slot_values {
    make read_back_from("") when "the first stored value"
    break read_back_from("    v7 = iadd v3, v2\n    store notrap aligned v1, v7\n") when "the first stored value"

    seed read_through_offsets {
        make read_through_offsets("v3") when "the value stored at 0"
        make read_through_offsets("v3+8") when "the value stored at 8"
        break read_through_offsets("v3+4") when "the value stored at 8"
    }
}
