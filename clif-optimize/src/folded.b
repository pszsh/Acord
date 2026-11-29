```rust
fn folded_in(text: &str) -> Result<(usize, usize), String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    let folded = fold_constants(&mut func);
    let left = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::SaddOverflow).count();
    Ok((folded, left))
}

fn folded(text: &str) -> Result<usize, String> {
    Ok(folded_in(text)?.0)
}

fn checked_adds_left(text: &str) -> Result<usize, String> {
    Ok(folded_in(text)?.1)
}
```

seed fold_constants {
    let constants = "function u0:0() -> i64, i8 {\nblock0:\n    v0 = iconst.i64 3\n    v1 = iconst.i64 12\n    v2, v3 = sadd_overflow v0, v1\n    return v2, v3\n}\n"
    make folded(constants) when 1
    make checked_adds_left(constants) when 0
    break folded("function u0:0(i64) -> i64, i8 {\nblock0(v0: i64):\n    v1 = iconst.i64 12\n    v2, v3 = sadd_overflow v0, v1\n    return v2, v3\n}\n") when 1
}
