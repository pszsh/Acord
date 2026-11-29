```rust
fn host_isa() -> Result<cranelift_codegen::isa::OwnedTargetIsa, String> {
    use cranelift_codegen::settings::{self, Configurable};
    let mut flags = settings::builder();
    flags.set("opt_level", "speed").map_err(|e| e.to_string())?;
    cranelift_codegen::isa::lookup_by_name(std::env::consts::ARCH).map_err(|e| e.to_string())?.finish(settings::Flags::new(flags)).map_err(|e| e.to_string())
}

fn after_inlining(text: &str) -> Result<Function, String> {
    let func = cranelift_reader::parse_functions(text).map_err(|e| format!("{text}: {e}"))?.remove(0);
    let mut units = vec![Unit { id: 0, func, limit: 0, overlaps: Overlaps::default() }];
    inline_bottom_up(&mut units, &*host_isa()?, &mut HashMap::new(), &mut |_, _, _| {});
    Ok(units.remove(0).func)
}

fn counted(func: &Function, opcode: Opcode) -> usize {
    func.layout.blocks().flat_map(|block| func.layout.block_insts(block)).filter(|&inst| func.dfg.insts[inst].opcode() == opcode).count()
}

fn read_twice_in_a_loop(between: &str) -> String {
    format!(
        "function u0:0(i64, i64, i64) -> i64 {{\nblock0(v0: i64, v1: i64, v30: i64):\n    v2 = iconst.i64 0\n    jump block1(v2)\nblock1(v3: i64):\n    v4 = iconst.i64 3\n    v5 = ishl v3, v4\n    v6 = iadd v0, v5\n    v7 = load.i64 notrap aligned v6\n    v8 = iconst.i64 0\n    v9 = icmp slt v7, v8\n    brif v9, block3, block2\nblock3 cold:\n    return v8\nblock2:\n{between}    v10 = load.i64 notrap aligned v6\n    v11 = iadd v10, v7\n    store notrap aligned v11, v6\n    v12 = iconst.i64 1\n    v13 = iadd v3, v12\n    v14 = icmp slt v13, v1\n    brif v14, block1(v13), block4\nblock4:\n    return v13\n}}\n"
    )
}

fn loads_after_inlining(between: &str) -> Result<usize, String> {
    after_inlining(&read_twice_in_a_loop(between)).map(|func| counted(&func, Opcode::Load))
}
```

seed inline_bottom_up {
    make loads_after_inlining("") when 1
    break loads_after_inlining("    store notrap aligned v1, v30\n") when 1
}
