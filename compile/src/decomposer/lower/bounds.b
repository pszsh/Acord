```rust
fn checked_products(switch: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn pick(x, c) {{\n    let r = 0\n    if (c > 0) {{ r = {switch} }}\n    return r * x\n}}\npick(3, 1)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble(program, acord_core::interp::limits::Limits::default())?;
    let heading = "== pick as i64 clif ==";
    let start = text.find(heading).ok_or_else(|| format!("no {heading} in the disassembly"))?;
    let section = &text[start + heading.len()..];
    let section = &section[..section.find("\n== ").unwrap_or(section.len())];
    Ok(section.matches("= smulhi").count())
}

fn divisions_by(step: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn bits(vm) {{\n    let y = 1\n    let n = 0\n    while (vm >= y) {{\n        if (floor(vm / y) % 2 == 1) {{ n = n + 1 }}\n        y = y * {step}\n    }}\n    return n\n}}\nbits(5)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble(program, acord_core::interp::limits::Limits::default())?;
    let heading = "== bits as i64 clif ==";
    let start = text.find(heading).ok_or_else(|| format!("no {heading} in the disassembly"))?;
    let section = &text[start + heading.len()..];
    let section = &section[..section.find("\n== ").unwrap_or(section.len())];
    Ok(section.matches("= sdiv").count() + section.matches("= udiv").count())
}

fn exits_in(function: &str, source: &str) -> Result<usize, String> {
    let program = acord_core::interp::parse_program(source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, acord_core::interp::limits::Limits::default(), false)?;
    let named = text.find(&format!("== {function} as i64 clif ==")).or_else(|| text.find(&format!("== {function}<")));
    let start = named.ok_or_else(|| format!("no integer CLIF for {function}"))?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or_else(|| format!("no integer CLIF for {function}"))?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches("ssub_overflow").count())
}

fn spread_exits(diff: &str) -> Result<usize, String> {
    exits_in("run", &format!(
        "enable i64\nfn imin(a, b) {{\n    if (a < b) {{ return a }}\n    return b\n}}\nfn imax(a, b) {{\n    if (a > b) {{ return a }}\n    return b\n}}\nfn constrain(diff, threshold, shift) {{\n    let adiff = abs(diff)\n    let v = imin(adiff, imax(0, threshold - floor(adiff / 2^shift)))\n    if (diff < 0) {{ return 0 - v }}\n    return v\n}}\nfn run(xs, n, t, s) {{\n    let sum = 0\n    let i = 0\n    while (i < n) {{\n        sum = sum + constrain({diff}, t, s)\n        i = i + 1\n    }}\n    return sum\n}}\nfn caller(n) {{\n    let xs = map(range(0, 8), |k| (k * 37 + n) % 256)\n    return run(xs, 8, n % 4 + 1, n % 3)\n}}\ncaller(5)"
    ))
}

fn window_checks(next: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn win(xs, n, m) {{\n    let d = xs[0]\n    let p = 0\n    let i = 0\n    while (i < n) {{\n        let e = {next}\n        p = d * 1099511627776\n        d = e\n        i = i + 1\n    }}\n    return p\n}}\nfn caller(v) {{\n    return win(map(range(0, 8), |k| (k * v) % 256), v % 8, v)\n}}\ncaller(5)"
    );
    Ok(crate::decomposer::lower::__sapling::integer_clif_of("caller", &source)?.matches(" cold:").count())
}

fn rotation_checks(last: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn rot(h, w) {{\n    let r0 = 0\n    let r1 = 0\n    let r2 = 1\n    let r3 = 2\n    let r4 = 3\n    let ab0 = 0\n    let ab1 = 1\n    let t0 = 0\n    let t1 = 0\n    let s = 0\n    while (h > 0) {{\n        s = (s + r3 * 400 + ab1 * 400) % w\n        t0 = r0\n        t1 = r1\n        r0 = r2\n        r1 = r3\n        r2 = r4\n        r3 = t0\n        r4 = {last}\n        t0 = ab0\n        ab0 = ab1\n        ab1 = t0\n        h = h - 1\n    }}\n    return s\n}}\nfn caller(v) {{\n    return rot(v, v % 1000 + 1)\n}}\ncaller(5)"
    );
    Ok(crate::decomposer::lower::__sapling::integer_clif_of("caller", &source)?.matches(" cold:").count())
}
```

seed combined {
    make checked_products("1") when 0
    break checked_products("2") when 0
}

seed powers_of_two {
    make divisions_by("2") when 0
    break divisions_by("3") when 0
}

seed crate::decomposer::interval::magnitude {
    make spread_exits("xs[i] - xs[0]") when 1
    break spread_exits("xs[i] - xs[0] + sum") when 1
}

seed values_read {
    make window_checks("xs[i]") when 1
    break window_checks("m") when 1
}

seed copy_sets {
    make rotation_checks("t1") when 4
    break rotation_checks("t1 + h") when 4
}
