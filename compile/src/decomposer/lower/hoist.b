```rust
fn exits_in_taps(written: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn taps(hor, ptrs, n) {{\n    let s = 0\n    let i = 0\n    while (i < n) {{\n        let k = 0\n        while (k < 3) {{\n            s = s + hor[ptrs[k] + i]\n            k = k + 1\n        }}\n{written}        i = i + 1\n    }}\n    return s\n}}\nfn caller(n) {{\n    return taps(map(range(0, 40), |j| j), [0, 10, 20], n)\n}}\ncaller(5)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, acord_core::interp::limits::Limits::default(), false)?;
    let start = text.find("== taps<").ok_or("no taps in the disassembly")?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or("no integer CLIF for taps")?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches(" cold:").count())
}
```

seed per_pass {
    make exits_in_taps("") when 7
    break exits_in_taps("        ptrs[0] = ptrs[0]\n") when 7
}
