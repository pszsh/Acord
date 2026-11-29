```rust
fn byte_reads_in_rows(shift: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn rows(a, n) {{\n    let r = 0\n    while (r < n) {{\n        let i = 0\n        while (i < 8) {{\n            a[{shift}] = a[r * 8 + i]\n            i = i + 1\n        }}\n        r = r + 1\n    }}\n    return a\n}}\nfn caller(n) {{\n    return rows(map(range(0, 80), |k| k % 200), n)\n}}\ncaller(3)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, acord_core::interp::limits::Limits::default(), false)?;
    let start = text.find("== rows<").ok_or("no rows in the disassembly")?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or("no integer CLIF for rows")?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches("uload8").count())
}

fn doubled_exits(v: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn doubled(x, v) {{\n    let n = 0\n    while (v >= 2) {{\n        v = floor(v / 2)\n        n = n + 1\n    }}\n    return x * 2^n\n}}\nfn caller(k) {{\n    return doubled(k % 1099511627776, {v})\n}}\ncaller(5)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, acord_core::interp::limits::Limits::default(), false)?;
    let heading = "== caller as i64 clif ==";
    let start = text.find(heading).ok_or("no integer CLIF for caller")?;
    let section = &text[start + heading.len()..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches(" cold:").count())
}
```

seed polynomial {
    make byte_reads_in_rows("(r + 1) * 8 + i") when 1
    break byte_reads_in_rows("r * 8 + i + 1") when 1
}

seed log2_passes {
    make doubled_exits("k % 4 + 1") when 0
    break doubled_exits("k % 1099511627776 + 1") when 0
}
