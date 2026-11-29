```rust
fn checks_left(text: &str) -> Result<usize, String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    prove_ranges(&mut func);
    let checked = |inst: Inst| {
        matches!(
            func.dfg.insts[inst].opcode(),
            Opcode::SaddOverflow | Opcode::SsubOverflow | Opcode::SmulOverflow | Opcode::UaddOverflow | Opcode::UsubOverflow | Opcode::UmulOverflow
        )
    };
    Ok(func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| checked(inst)).count())
}

fn moved_toward(toward: &str) -> String {
    format!(
        "function u0:0(i64, i64) -> i64 {{\nblock0(v0: i64, v1: i64):\n    v2 = iconst.i64 {toward}\n    v3, v4 = ssub_overflow v2, v0\n    brif v4, block1, block2\nblock1:\n    v9 = iconst.i64 0\n    return v9\nblock2:\n    v5 = sshr v3, v1\n    v6, v7 = sadd_overflow v0, v5\n    brif v7, block1, block3\nblock3:\n    return v6\n}}\n"
    )
}

fn loop_counted_down(passes: &str) -> String {
    format!(
        "function u0:0(i64) -> i64 {{\nblock0(v0: i64):\n    v1 = iconst.i64 {passes}\n    jump block1(v1)\nblock1(v2: i64):\n    brif v2, block2, block3\nblock2:\n    v3 = iconst.i64 -1\n    v4 = iadd v2, v3\n    v5 = iconst.i64 0\n    v6 = icmp sgt v4, v5\n    brif v6, block1(v4), block3\nblock3:\n    return v2\n}}\n"
    )
}

fn loops_in_a_row(count: usize, last_steps_by_n: bool) -> String {
    let over = 2 * count + 2;
    let mut text = String::from("function u0:0(i64) -> i64 {\nblock0(v0: i64):\n    v1 = iconst.i64 0\n    jump block1(v1)\n");
    for j in 0..count {
        let (head, body, next) = (2 * j + 1, 2 * j + 2, 2 * j + 3);
        let i = 10 * j + 10;
        let (more, one, sum, overflowed) = (i + 1, i + 2, i + 3, i + 4);
        text.push_str(&format!("block{head}(v{i}: i64):\n    v{more} = icmp slt v{i}, v0\n    brif v{more}, block{body}, block{next}(v1)\n"));
        let step = if last_steps_by_n && j + 1 == count { "v0".to_string() } else { format!("v{one}") };
        text.push_str(&format!("block{body}:\n    v{one} = iconst.i64 1\n    v{sum}, v{overflowed} = sadd_overflow v{i}, {step}\n    brif v{overflowed}, block{over}, block{head}(v{sum})\n"));
    }
    text.push_str(&format!("block{}(v9: i64):\n    return v9\nblock{over}:\n    return v0\n}}\n", 2 * count + 1));
    text
}

fn decided_compares(text: &str) -> Result<usize, String> {
    let mut func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    let before = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::Icmp).count();
    prove_ranges(&mut func);
    let after = func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode() == Opcode::Icmp).count();
    Ok(before - after)
}

fn remainder_then_scaled(mask: &str) -> String {
    format!(
        "function u0:0(i64) -> i64 {{\nblock0(v0: i64):\n    v1 = iconst.i64 0x7fff_ffff_ffff_ffff\n    v2 = band v0, v1\n    v3 = iconst.i64 5\n    v4 = sshr v2, v3\n    v5 = iconst.i64 58\n    v6 = ushr v4, v5\n    v7 = iadd v2, v6\n    v8 = iconst.i64 {mask}\n    v9 = band v7, v8\n    v10 = isub v2, v9\n    v11 = iconst.i64 0x0100_0000_0000_0000\n    v12 = imul v10, v11\n    v13 = iconst.i64 0x4000_0000_0000_0000\n    v14, v15 = sadd_overflow v12, v13\n    brif v15, block1, block2\nblock1:\n    return v0\nblock2:\n    return v14\n}}\n"
    )
}

fn narrowed_and_widened(wide: &str, narrow: &str, mask: &str) -> String {
    let masked = match wide {
        "i64" => format!("    v1 = iconst.i64 {mask}\n"),
        _ => format!("    v5 = iconst.i64 {mask}\n    v1 = uextend.{wide} v5\n"),
    };
    format!("function u0:0({wide}) -> {wide} {{\nblock0(v0: {wide}):\n{masked}    v2 = band v0, v1\n    v3 = ireduce.{narrow} v2\n    v4 = sextend.{wide} v3\n    return v4\n}}\n")
}

fn moved_by_a_shifted_other_value() -> String {
    moved_toward("32768").replace("v5 = sshr v3, v1", "v5 = sshr v1, v1")
}

fn returned_by(wide: &str, narrow: &str, mask: &str) -> Result<String, String> {
    let text = narrowed_and_widened(wide, narrow, mask);
    let mut func = cranelift_reader::parse_functions(&text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    prove_ranges(&mut func);
    let entry = func.layout.entry_block().ok_or("the function has an entry block")?;
    let ret = func.layout.last_inst(entry).ok_or("the entry block returns")?;
    let returned = func.dfg.resolve_aliases(func.dfg.inst_args(ret)[0]);
    Ok(match func.dfg.value_def(returned).inst() {
        Some(inst) => format!("{:?}", func.dfg.insts[inst].opcode()),
        None => "a parameter".to_string(),
    })
}
```

seed prove_ranges {
    make checks_left(moved_toward("32768")) when 1
    break checks_left(moved_by_a_shifted_other_value()) when 1
}

seed prove_ranges {
    make decided_compares(loop_counted_down("10")) when 0
    break decided_compares(loop_counted_down("1")) when 0
}

seed prove_ranges {
    make checks_left(remainder_then_scaled("-64")) when 0
    break checks_left(remainder_then_scaled("-63")) when 0
}

seed prove_ranges {
    make checks_left("function u0:0(i64, i64) -> i64 {\nblock0(v0: i64, v1: i64):\n    v2 = iconst.i64 9\n    v3 = icmp ult v0, v2\n    v4 = uextend.i64 v3\n    v9, v10 = umul_overflow v4, v1\n    brif v10, block1, block2\nblock1:\n    return v0\nblock2:\n    return v9\n}\n") when 0
    break checks_left("function u0:0(i64, i64) -> i64 {\nblock0(v0: i64, v1: i64):\n    v2 = iconst.i64 9\n    v3 = icmp ult v0, v2\n    v4 = uextend.i64 v3\n    v5 = iconst.i64 1\n    v6 = iadd v4, v5\n    v9, v10 = umul_overflow v6, v1\n    brif v10, block1, block2\nblock1:\n    return v0\nblock2:\n    return v9\n}\n") when 0
}

seed prove_ranges {
    make returned_by("i64", "i32", "0xffff") when "Band"
    break returned_by("i64", "i32", "0xffff_ffff") when "Band"
    break returned_by("i128", "i64", "0xffff") when "Band"
}

seed prove_ranges {
    make checks_left(loops_in_a_row(200, false)) when 0
    break checks_left(loops_in_a_row(200, true)) when 0
}
