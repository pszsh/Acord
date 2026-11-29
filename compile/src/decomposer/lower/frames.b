```rust
fn births_in(source: &str) -> Result<Vec<(String, Option<i64>)>, String> {
    let program = acord_core::interp::parse_program(source).map_err(|e| format!("{source:?}: {e:?}"))?;
    let Some(Stmt::FnDef { params, body, .. }) = program.first() else {
        return Err(format!("{source:?} opens with no function"));
    };
    let names: Vec<String> = params.iter().map(|(name, _)| name.clone()).collect();
    let mut births: Vec<(String, Option<i64>)> = frame_classes(&names, body).births.into_iter().map(|(name, born)| (name, born.count())).collect();
    births.sort();
    Ok(births)
}

fn births(source: &str) -> Result<Vec<String>, String> {
    Ok(births_in(source)?.into_iter().map(|(name, count)| format!("{name} {}", count.map_or_else(|| "uncounted".to_string(), |n| n.to_string()))).collect())
}
```

seed frame_classes {
    make births("fn f(w) {\n    let n = w * 4\n    let t = map(range(0, n), |k| 0)\n    t[1] = w\n    return t[1]\n}") when ["t uncounted"]
    break births("fn f(w) {\n    let n = w * 4\n    let s = 0\n    if (w > 0) {\n        let t = map(range(0, n), |k| 0)\n        t[1] = w\n        s = t[1]\n    }\n    return s\n}") when ["t uncounted"]
}

seed frame_classes {
    make births("fn f(n) {\n    let t = map(range(0, 16), |k| 0)\n    t[3] = n\n    let u = t\n    return u[3] + len(t)\n}") when ["t 16"]
    break births("fn f(n) {\n    let t = map(range(0, 16), |k| 0)\n    t[3] = n\n    let u = t\n    return keep(u)\n}") when ["t 16"]
}
