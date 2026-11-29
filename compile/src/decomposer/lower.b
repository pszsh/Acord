```rust
fn nest_size(inner_bound: &str) -> Result<Option<i128>, String> {
    let source = format!(
        "fn f(xs, n) {{\n    let s = 0\n    let y = 0\n    while (y < 4) {{\n        let x = 0\n        while (x < {inner_bound}) {{\n            s = s + xs[y * 4 + x]\n            x = x + 1\n        }}\n        y = y + 1\n    }}\n    return s\n}}"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    match program.first() {
        Some(Stmt::FnDef { body, .. }) => Ok(unrolled_size(body)),
        _ => Err(format!("{source:?} opens with no function")),
    }
}

fn prechecked_shifts(step: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn halve(xs, r, n) {{\n    let i = 0\n    while (i < n) {{\n        xs[i] = floor(xs[i] / 2^r)\n        {step}\n        i = i + 1\n    }}\n    return xs\n}}\nfn go(n) {{\n    let xs = map(range(0, 8), |k| k * 100)\n    return halve(xs, xs[1] - n, 8)\n}}\ngo(97)\n"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble(program, Limits::default())?;
    let clif = text.split("\n== ").find(|section| section.starts_with("halve") && section.contains("as i64 clif")).ok_or_else(|| format!("no i64 CLIF for halve in:\n{text}"))?;
    Ok(clif.lines().filter(|line| line.contains(" ule ") && line.contains("= 62")).count())
}

fn exits_in_rows(index: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn rows(data, c) {{\n    let s = 0\n    let y = 0\n    while (y < 4) {{\n        let x = 0\n        while (x < 4) {{\n            s = s + data[{index}]\n            x = x + 1\n        }}\n        y = y + 1\n    }}\n    return s\n}}\nfn caller(c) {{\n    return rows(map(range(0, 40), |j| j), c)\n}}\ncaller(3)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, Limits::default(), false)?;
    let start = text.find("== rows<").ok_or("no rows in the disassembly")?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or("no integer CLIF for rows")?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches(" cold:").count())
}

fn slot_traffic_in_rows(extra: &str, dir: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn rows(data, c, n) {{\n    let tmp = map(range(0, 16), |k| 0)\n    let y = 0\n    while (y < 4) {{\n        let x = 0\n        while (x < 4) {{\n            tmp[y * 4 + x] = data[c + y + x * 4] % 256\n            x = x + 1\n        }}\n        y = y + 1\n    }}\n    let s = 0\n    let i = 0\n    while (i < 16) {{\n        s = s + tmp[i] * (i + 1)\n        i = i + 1\n    }}\n{extra}    return s\n}}\nfn caller(c) {{\n    return rows(map(range(0, 40), |j| j), 3, c)\n}}\n"
    );
    let dir = std::env::temp_dir().join(dir);
    let _ = std::fs::remove_dir_all(&dir);
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let jit = crate::decomposer::engine::Decomposer::build_recording_passes(program, Limits::default(), dir.clone())?;
    let mut interp = acord_core::interp::Interpreter::new();
    interp.exec(&source).map_err(|e| format!("{e:?}"))?;
    interp.set_compiled_dispatch(std::rc::Rc::new(jit));
    interp.eval("caller(3)").map_err(|e| format!("{e:?}"))?;
    let mut found = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.filter_map(|entry| entry.ok()).map(|entry| entry.path());
    let function = found.find(|path| path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("rows<") && n.ends_with("$int"))).ok_or("rows has no integer build")?;
    let mut steps: Vec<std::path::PathBuf> = std::fs::read_dir(&function).map_err(|e| e.to_string())?.filter_map(|entry| entry.ok()).map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|e| e == "clif")).collect();
    steps.sort();
    let last = steps.last().ok_or("rows has no recorded pass")?;
    let text = std::fs::read_to_string(last).map_err(|e| e.to_string())?;
    Ok(text.lines().filter(|line| line.contains("stack_addr")).count())
}

fn product_checks_in_scaled(other: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn scaled(xs, n, k) {{\n    let s = 0\n    let i = 0\n    while (i < n) {{\n        s = s + xs[i] * {other}\n        i = i + 1\n    }}\n    return s\n}}\nfn caller(v) {{\n    let n = 3\n    return scaled([v, v + 1, v * 2], n, v)\n}}\ncaller(4)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, Limits::default(), false)?;
    let start = text.find("== scaled<").ok_or("no scaled in the disassembly")?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or("no integer CLIF for scaled")?;
    let section = &section[heading_end..];
    let section = &section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)];
    Ok(section.matches(" cold:").count())
}

pub(in crate::decomposer) fn integer_clif_of(function: &str, source: &str) -> Result<String, String> {
    let program = acord_core::interp::parse_program(source).map_err(|d| d.message)?;
    let text = crate::decomposer::engine::Decomposer::disassemble_checked(program, Limits::default(), false)?;
    let named = text.find(&format!("== {function} as i64 clif ==")).or_else(|| text.find(&format!("== {function}<")));
    let start = named.ok_or_else(|| format!("no integer CLIF for {function}"))?;
    let section = &text[start..];
    let heading_end = section.find(" as i64 clif ==").ok_or_else(|| format!("no integer CLIF for {function}"))?;
    let section = &section[heading_end..];
    Ok(section[..section[1..].find("\n== ").map_or(section.len(), |at| at + 1)].to_string())
}

fn differences_checked(right: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn spread(xs, ys, n) {{\n    let t = 0\n    let i = 0\n    while (i < n) {{\n        if (t < 0) {{ return t }}\n        let d = xs[i] - {right}\n        t = d\n        i = i + 1\n    }}\n    return t\n}}\nfn caller(v) {{\n    let xs = map(range(0, 8), |k| k * v)\n    let ys = map(range(0, 8), |k| k + v)\n    return spread(xs, ys, v % 8)\n}}\ncaller(5)"
    );
    Ok(integer_clif_of("spread", &source)?.matches("ssub_overflow").count())
}

fn loads_in_sums(passes: &str) -> Result<usize, String> {
    let padding: String = (0..84).map(|at| format!("        let pad{at} = k\n")).collect();
    let source = format!(
        "enable i64\nfn sums(xs) {{\n    let s = 0\n    let k = 0\n    while (k < {passes}) {{\n{padding}        s = s + xs[k] % 7\n        k = k + 1\n    }}\n    return s\n}}\nfn caller(v) {{\n    return sums(map(range(0, 4), |k| k * v - 9))\n}}\ncaller(5)"
    );
    Ok(integer_clif_of("sums", &source)?.matches("load").count())
}

fn unrolled(inner_bound: &str) -> Result<i128, String> {
    nest_size(inner_bound)?.ok_or_else(|| format!("a nest bounded by {inner_bound} does not unroll"))
}
```

seed unrolled_size {
    make unrolled("4") when 48
    break unrolled("n") when 48
}

seed shifts_in {
    make prechecked_shifts("let s = 0") when 1
    break prechecked_shifts("r = floor(r / 1)") when 1
}

seed untouched_boxes {
    make exits_in_rows("c + y + x * 4") when 5
    break exits_in_rows("c + y * y + x") when 5
}

seed pinned_everywhere {
    make slot_traffic_in_rows("", "acord-sapling-pinned-tmp") when 0
    break slot_traffic_in_rows("    s = s + tmp[n % 16]\n", "acord-sapling-unpinned-tmp") when 0
}

seed multiplied_arrays {
    make product_checks_in_scaled("3") when 5
    break product_checks_in_scaled("k") when 5
}

seed multiplied_arrays {
    make differences_checked("ys[i]") when 0
    break differences_checked("n") when 0
}

seed unrolls_at {
    make loads_in_sums("2") when 12
    break loads_in_sums("3") when 12
}
