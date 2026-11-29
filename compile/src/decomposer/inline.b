```rust
fn decoder_called(from_driver: &str) -> Result<bool, String> {
    let source = format!(
        "fn decode(xs, at) {{\n    let i = 0\n    while (i < 3) {{\n        xs[at + i] = xs[at + i] + 1\n        i = i + 1\n    }}\n    return xs\n}}\nfn drive(n) {{\n    let xs = map(range(0, 8), |k| 0)\n    let c = 0\n{from_driver}    return xs[0]\n}}\n"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let defined: Vec<(String, Vec<String>, Vec<Stmt>)> = program
        .iter()
        .filter_map(|s| match s {
            Stmt::FnDef { name, params, body, .. } => Some((name.clone(), params.iter().map(|(p, _)| p.clone()).collect(), body.clone())),
            _ => None,
        })
        .collect();
    let fns: Vec<(&str, &[String], &[Stmt])> = defined.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b.as_slice())).collect();
    Ok(called_once_in_a_loop(&fns, &HashMap::new(), "decode"))
}

fn literal_tests_in(stmts: &[Stmt], against: f64) -> usize {
    fn in_expr(e: &Expr, against: f64) -> usize {
        match e {
            Expr::BinOp(Op::Gt, a, b) if matches!((&**a, &**b), (Expr::Num(_), Expr::Num(k)) if *k == against) => 1,
            Expr::BinOp(_, a, b) => in_expr(a, against) + in_expr(b, against),
            _ => 0,
        }
    }
    stmts
        .iter()
        .map(|s| match s {
            Stmt::IfElse(c, then, els) => in_expr(c, against) + literal_tests_in(then, against) + els.as_deref().map_or(0, |e| literal_tests_in(e, against)),
            Stmt::While(c, body) => in_expr(c, against) + literal_tests_in(body, against),
            Stmt::ForLoop(_, _, body) => literal_tests_in(body, against),
            _ => 0,
        })
        .sum()
}

fn widths_inlined(chosen: &str) -> Result<usize, String> {
    let source = format!(
        "fn filt(x, wd) {{\n    let r = x\n    if (wd > 4) {{ r = r + 1 }}\n    if (wd > 8) {{ r = r + 2 }}\n    return r\n}}\nfn drive(n) {{\n    let s = 0\n    let c = 0\n    while (c < n) {{\n{chosen}        s = filt(s, 4 * 2^idx)\n        c = c + 1\n    }}\n    return s\n}}\n"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let defined: Vec<(String, Vec<String>, Vec<Stmt>)> = program
        .iter()
        .filter_map(|s| match s {
            Stmt::FnDef { name, params, body, .. } => Some((name.clone(), params.iter().map(|(p, _)| p.clone()).collect(), body.clone())),
            _ => None,
        })
        .collect();
    let fns: Vec<(&str, &[String], &[Stmt])> = defined.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b.as_slice())).collect();
    let user: HashSet<String> = defined.iter().map(|(n, ..)| n.clone()).collect();
    let inlined = inline_leaves(&fns, &user, &HashSet::new(), false);
    let drive = inlined.bodies.get("drive").ok_or("drive takes filt's body")?;
    Ok(literal_tests_in(drive, 4.0))
}
```

seed called_once_in_a_loop {
    make decoder_called("    while (c < n) {\n        xs = decode(xs, (c % 2) * 4)\n        c = c + 1\n    }\n")
    break decoder_called("    xs = decode(xs, 4)\n")
}

seed inline_leaves {
    make widths_inlined("        let idx = 0\n        if (c % 3 == 1) { idx = 1 }\n        if (c % 3 == 2) { idx = 2 }\n") when 3
    break widths_inlined("        let idx = c % 3\n") when 3
}
