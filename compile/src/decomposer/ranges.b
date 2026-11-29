```rust
fn ranges_of(src: &str) -> Result<Ranges, String> {
    let stmts = acord_core::interp::parse_program(src).map_err(|d| d.message)?;
    let defs: Vec<(String, Vec<String>, Rc<Vec<Stmt>>)> = stmts
        .iter()
        .filter_map(|s| match s {
            Stmt::FnDef { name, params, body, .. } => Some((name.clone(), params.iter().map(|(p, _)| p.clone()).collect(), Rc::new(body.clone()))),
            _ => None,
        })
        .collect();
    let whole: Vec<(&str, &[String], &[Stmt])> = defs.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b.as_slice())).collect();
    let integral = Integrality::analyze(&whole);
    let view: Vec<FnBody> = defs.iter().map(|(n, p, b)| (n.as_str(), p.as_slice(), b)).collect();
    Ok(Ranges::analyze(&view, &integral, &escaping(&stmts)))
}

const RECORDS: &str = "fn bump(state, at) {\n    state[at + 1] = state[at + 1] + 1\n    return state\n}\nfn run(n) {\n    let state = map(range(0, 8), |k| 0)\n    let c = 0\n    while (c < n) {\n        state = bump(state, (c % 4) * 2)\n        c = c + 1\n    }\n    return state[1]\n}";

fn trusted_in_run(src: &str) -> Result<bool, String> {
    Ok(ranges_of(src)?.rung_trusted("run", "state"))
}

const OFFSET_RECORDS: &str = "fn run(n) {\n    let state = map(range(0, 16), |k| 0)\n    let s = 0\n    let t = 0\n    while (s < n) {\n        let at = (s % 4) * 4\n        let k = s % 3\n        t = t + state[at + k]\n        state[at + 3] = s % 5\n        s = s + 1\n    }\n    return t\n}";

fn run_of_offsets(unbound: i64) -> Result<Option<(i64, i64)>, String> {
    let ranges = ranges_of(OFFSET_RECORDS)?;
    let class = ranges.class("run", "state").ok_or("state has no class")?;
    for residue in 0..4 {
        match residue == unbound {
            true => ranges.unbind_field(class, residue),
            false => ranges.observe_field(class, residue, Interval::between(0, 5)),
        };
    }
    let index = Expr::BinOp(Op::Add, Box::new(Expr::Ident("at".to_string())), Box::new(Expr::Ident("k".to_string())));
    Ok(ranges.offset_run("run", "state", &index).map(|run| (run.least, run.most)))
}

fn held_by_the_parameter(other: &str) -> Result<Interval, String> {
    let source = format!(
        "enable i64\nfn scaled(taps, n) {{\n    let s = 0\n    let i = 0\n    while (i < n) {{\n        if (s < 0) {{ return s }}\n        s = s + taps[i % 4] * 1000\n        i = i + 1\n    }}\n    return s\n}}\nfn run(n) {{\n    let taps = [3, 7, 200, 255]\n    let other = {other}\n    return scaled(taps, n) + scaled(other, n)\n}}\nrun(1)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let built = crate::decomposer::engine::Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    Ok(built.ranges.parameter_held("scaled", 0))
}

fn brightened_parameter(exit: &str) -> Result<Interval, String> {
    let source = format!(
        "enable i64\nfn brighten(dst, n) {{\n    let i = 0\n    while (i < n) {{\n{exit}        let v = dst[i] + 40\n        if (v > 255) {{ v = 255 }}\n        dst[i] = v\n        i = i + 1\n    }}\n    return dst\n}}\nfn caller(n) {{\n    let dst = map(range(0, n), |k| k % 256)\n    return brighten(dst, n)\n}}\ncaller(3)"
    );
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let built = crate::decomposer::engine::Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    Ok(built.ranges.parameter_held("brighten", 0))
}

fn packed_checks(read: &str) -> Result<usize, String> {
    let source = format!(
        "enable i64\nfn packed(n) {{\n    let buf = map(range(0, 8), |k| 0)\n    let i = 0\n    while (i < 4) {{\n        buf[i] = (n + i) % 16\n        buf[4 + i] = n * 1000000 + i\n        i = i + 1\n    }}\n    return buf[{read}] * 1099511627776\n}}\npacked(5)"
    );
    Ok(crate::decomposer::lower::__sapling::integer_clif_of("packed", &source)?.matches(" cold:").count())
}

const PICKED: &str = "fn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn picked(w, i) {\n    if (i < 0) { return none() }\n    return w[i % 4]\n}\n";

fn picked_length(caller: &str) -> Result<Option<i64>, String> {
    let source = format!("enable i64\n{PICKED}{caller}picked([1, 2, 3, 4], 1)");
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let built = crate::decomposer::engine::Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    let class = built.ranges.parameter_class("picked", 0).ok_or("picked's w has a class")?;
    Ok(built.ranges.class_length(class))
}

use crate::decomposer::interval::__sapling::spoken;

fn records_trusted(also_pushed: bool) -> Result<bool, String> {
    match also_pushed {
        false => trusted_in_run(RECORDS),
        true => trusted_in_run(&RECORDS.replace("        c = c + 1
", "        state = push(state, 99999)
        c = c + 1
")),
    }
}

fn offsets_run(unbound: i64) -> Result<String, String> {
    Ok(run_of_offsets(unbound)?.map_or_else(|| "nothing".to_string(), |(least, most)| format!("{least} to {most}")))
}

fn held(other: &str) -> Result<String, String> {
    held_by_the_parameter(other).map(spoken)
}

fn brightened(exit: &str) -> Result<String, String> {
    brightened_parameter(exit).map(spoken)
}

fn picked(caller: &str) -> Result<i64, String> {
    picked_length(caller)?.ok_or_else(|| "w has no length".to_string())
}
```

seed Ranges::rung_trusted {
    make records_trusted(false)
    break records_trusted(true)
}

seed Ranges::offset_run {
    make offsets_run(3) when "0 to 2"
    break offsets_run(1) when "0 to 2"
}

seed Ranges::parameter_held {
    make held("[1, 2, 3, 4]") when "0 to 255, whole"
    break held("[1, 2, 3, n * 1000]") when "0 to 255, whole"
}

seed Ranges::reached_by_unfed_parameters {
    make brightened("") when "any number"
    break brightened("        if (i < 0) { return dst }\n") when "any number"
}

seed values_over_spans {
    make packed_checks("n % 4") when 11
    break packed_checks("n % 8") when 11
}

seed Ranges::class_length {
    make picked("fn caller(i) {\n    return picked(map(range(0, 4), |k| k + 1), i)\n}\n") when 4
    break picked("fn caller(i) {\n    return picked(map(range(0, 4), |k| k + 1), i)\n}\nfn passing(v) {\n    return picked(v, 0)\n}\n") when 4
}
