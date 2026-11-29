```rust
fn picked_extreme(source: &str) -> Result<Option<Extreme>, String> {
    let program = acord_core::interp::parse_program(source).map_err(|d| d.message)?;
    let [Stmt::IfElse(cond, then, Some(els))] = program.as_slice() else { return Err(format!("{source} is not one if with an else")) };
    Ok(extreme_of_if(cond, then, els).map(|(extreme, ..)| extreme))
}

fn negations(bound: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn none() {{\n    for k in range(0, 1) {{\n        return k\n    }}\n    return 0\n}}\nfn constrain(d) {{\n    let v = {bound}\n    if (d < 0) {{ return 0 - v }}\n    return v\n}}\nfn total(xs, n) {{\n    if (n < 0) {{ return none() }}\n    let s = 0\n    let i = 0\n    while (i < n) {{\n        s = s + constrain(xs[i])\n        i = i + 1\n    }}\n    return s\n}}\nfn caller(n) {{\n    return total([n, 0 - n, n + 1, 0 - 2], n)\n}}\ncaller(4)"
    );
    Ok(crate::decomposer::lower::__sapling::integer_clif_of("total", &source)?.matches(" ineg").count())
}

fn extreme(source: &str) -> Result<String, String> {
    Ok(picked_extreme(source)?.map_or_else(|| "nothing".to_string(), |extreme| format!("{extreme:?}")))
}
```

seed extreme_of_if {
    make extreme("if (a >= 0 && b < 0) { r = a } else { if (a < 0 && b >= 0) { r = b } else { if (a < b) { r = a } else { r = b } } }") when "UnsignedLeast"
    break extreme("if (a >= 0 && b < 0) { r = a } else { if (a < 0 && b >= 0) { r = a } else { if (a < b) { r = a } else { r = b } } }") when "UnsignedLeast"
}

seed extreme_of_if {
    make extreme("if (0 > b) { r = 0 } else { r = b }") when "SignedMost"
    break extreme("if (1 > b) { r = 1 } else { r = b }") when "SignedMost"
}

seed sign_chosen {
    make negations("abs(d) % 16") when 2
    break negations("d") when 2
}
