```rust
fn passed_in(text: &str) -> Result<(usize, Vec<bool>), String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    let passed = pass_known_constants(&mut func);
    let entry = func.layout.entry_block().expect("the function has a block");
    let last = func.layout.last_inst(entry).expect("the entry block ends in a branch");
    let InstructionData::Brif { blocks: [taken, otherwise], .. } = func.dfg.insts[last] else { return Err(format!("{text}: the entry block does not end in brif")) };
    let constants = [taken, otherwise]
        .iter()
        .map(|call| call.args(&func.dfg.value_lists).next().is_some_and(|arg| matches!(arg, BlockArg::Value(v) if is_constant(&func, v))))
        .collect();
    Ok((passed, constants))
}

fn params_and_splits_left(text: &str) -> Result<(usize, usize), String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    settle_constant_params(&mut func);
    share_splits(&mut func);
    let entry = func.layout.entry_block();
    let params = func.layout.blocks().filter(|&block| Some(block) != entry).map(|block| func.dfg.block_params(block).len()).sum();
    let splits = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::Isplit).count();
    Ok((params, splits))
}

fn flag_loop(back: &str) -> String {
    format!(
        "function u0:0(i64) -> i64 {{\nblock0(v0: i64):\n    v1 = iconst.i64 1\n    jump block1(v1, v0)\nblock1(v2: i64, v3: i64):\n    v4 = iconst.i64 {back}\n    v5 = iconst.i64 -1\n    v6 = iadd v3, v5\n    brif v6, block1(v4, v6), block2\nblock2:\n    return v2\n}}\n"
    )
}

fn split_twice(second_in: &str) -> String {
    let (below, beside) = match second_in {
        "below" => ("    v5, v6 = isplit v1\n", ""),
        _ => ("", "    v5, v6 = isplit v1\n"),
    };
    format!(
        "function u0:0(i64, i64) -> i64 {{\nblock0(v0: i64, v10: i64):\n    v1 = load.i128 notrap aligned v0\n    brif v10, block1, block2\nblock1:\n    v3, v4 = isplit v1\n{below}    return v3\nblock2:\n{beside}    v7 = iconst.i64 0\n    return v7\n}}\n"
    )
}

fn branch_on(compare: &str) -> String {
    format!(
        "function u0:0(i64) -> i64 {{
block0(v0: i64):
    v1 = iconst.i64 1
    v2 = icmp {compare} v0, v1
    brif v2, block1(v0), block2(v0)
block1(v3: i64):
    return v3
block2(v4: i64):
    return v4
}}
"
    )
}

fn constants_passed(compare: &str) -> Result<usize, String> {
    Ok(passed_in(&branch_on(compare))?.0)
}

fn edges_passing_the_constant(compare: &str) -> Result<Vec<bool>, String> {
    Ok(passed_in(&branch_on(compare))?.1)
}

fn params_left(text: &str) -> Result<usize, String> {
    Ok(params_and_splits_left(text)?.0)
}

fn splits_left(text: &str) -> Result<usize, String> {
    Ok(params_and_splits_left(text)?.1)
}
```

seed pass_known_constants {
    make constants_passed("eq") when 1
    make edges_passing_the_constant("eq") when [true, false]
    break edges_passing_the_constant("slt") when [true, false]
}

seed settle_constant_params {
    make params_left(flag_loop("1")) when 1
    make splits_left(flag_loop("1")) when 0
    break params_left(flag_loop("0")) when 1
}

seed share_splits {
    make splits_left(split_twice("below")) when 1
    make params_left(split_twice("below")) when 0
    break splits_left(split_twice("beside")) when 1
}
