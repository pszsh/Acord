```rust
const RAW_RECORDS: &str = "fn run(n) {\n    let state = map(range(0, 4), |k| 0)\n    let s = 0\n    while (s < n) {\n        state[(s % 2) * 2 + 1] = state[(s % 2) * 2 + 1] + 1\n        s = s + 1\n    }\n    return state[1]\n}";

fn widened_from_raw(src: &str) -> Result<Option<Vec<i128>>, String> {
    let program = acord_core::interp::parse_program(src).map_err(|d| d.message)?;
    let built = Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    let class = built.ranges.class("run", "state").ok_or("state has no class")?;
    built.unsigned.borrow_mut().entry("run".to_string()).or_default().fields.insert((class, 1));
    let raw = from_wholes(&[3, -5, 4, 7], Stored::I64);
    let widened = built.unrawed(raw, class).map(wholes);
    release(raw);
    Ok(widened)
}

const SMALL_TAPS: &str = "enable i64\nfn scaled(taps, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        if (s < 0) { return s }\n        s = s + taps[i % 4] * 1000\n        i = i + 1\n    }\n    return s\n}\nfn run(n) {\n    let taps = [3, 7, 200, 255]\n    let other = [1, 2, 3, 4]\n    return scaled(taps, n) + scaled(other, n)\n}\nrun(1)";

fn let_in_at_the_door(element: f64) -> Result<bool, String> {
    let program = acord_core::interp::parse_program(SMALL_TAPS).map_err(|d| d.message)?;
    let built = Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    Ok(built.elements_held("scaled", 0, &Value::Array(vec![Value::Number(element), Value::Number(1.0)])))
}

const PICKED: &str = "enable i64\nfn none() {\n    for k in range(0, 1) {\n        return k\n    }\n    return 0\n}\nfn picked(w, i) {\n    if (i < 0) { return none() }\n    return w[i % 4]\n}\nfn caller(i) {\n    return picked(map(range(0, 4), |k| k + 1), i)\n}\ncaller(1)";

fn length_let_in(given: usize) -> Result<bool, String> {
    let program = acord_core::interp::parse_program(PICKED).map_err(|d| d.message)?;
    let built = Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    let w = Value::Array((1..=given).map(|k| Value::Number(k as f64)).collect());
    Ok(built.lengths_held(built.ranges.parameter_class("picked", 0), &w))
}

fn run_past_the_door(given: usize) -> Result<Result<String, String>, String> {
    let program = acord_core::interp::parse_program(PICKED).map_err(|d| d.message)?;
    let built = Decomposer::build(program, acord_core::interp::limits::Limits::default())?;
    let mut interp = Interpreter::new();
    interp.exec(PICKED).map_err(|e| format!("{e:?}"))?;
    let args = [Value::Array((1..=given).map(|k| Value::Number(k as f64)).collect()), Value::Number(1.0)];
    let target = built.whole_target("picked", &args).ok_or("picked has an integer build")?;
    let whole = built.whole_args(&target, &args).ok_or("w and i fit the integer build")?;
    Ok(built.run_whole(&mut interp, 0, &target, whole).map(|v| v.display()))
}

const SCALED_ELEMENTS: &str = "enable i64\nfn scaled(xs, n) {\n    let s = 0\n    let i = 0\n    while (i < n) {\n        s = s + xs[i] * 3\n        i = i + 1\n    }\n    return s\n}\nfn caller(v) {\n    let n = 3\n    return scaled([v, v + 1, v * 2], n)\n}\n";

fn entry_replaced_by(v: &str) -> Result<bool, String> {
    let program = acord_core::interp::parse_program(SCALED_ELEMENTS).map_err(|d| d.message)?;
    let built = Rc::new(Decomposer::build(program, acord_core::interp::limits::Limits::default())?);
    let entry_of_scaled = |jit: &Decomposer| jit.whole.borrow().entries.iter().find(|(name, _)| name.starts_with("scaled<")).map(|(_, e)| e.entry as usize);
    let before = entry_of_scaled(&built).ok_or("scaled has an integer build")?;
    let mut interp = Interpreter::new();
    interp.exec(SCALED_ELEMENTS).map_err(|e| format!("{e:?}"))?;
    interp.set_compiled_dispatch(built.clone());
    interp.eval(&format!("caller({v})")).map_err(|e| format!("{e:?}"))?;
    let after = entry_of_scaled(&built).ok_or("scaled keeps an integer build")?;
    Ok(before != after)
}

fn widened(also_pushed: bool) -> Result<Vec<String>, String> {
    let source = match also_pushed {
        false => RAW_RECORDS.to_string(),
        true => RAW_RECORDS.replace("        s = s + 1
", "        state = push(state, 0)
        s = s + 1
"),
    };
    let widened = widened_from_raw(&source)?.ok_or("the records are not held as raw bits")?;
    Ok(widened.iter().map(i128::to_string).collect())
}

fn door(given: usize) -> Result<String, String> {
    run_past_the_door(given)?
}
```

seed Decomposer::unrawed {
    make widened(false) when ["3", "18446744073709551611", "4", "7"]
    break widened(true) when ["3", "18446744073709551611", "4", "7"]
}

seed Decomposer::elements_held {
    make let_in_at_the_door(4611686018427387904) when false
    break let_in_at_the_door(200) when false
}

seed Decomposer::lengths_held {
    make length_let_in(3) when false
    break length_let_in(4) when false
}

seed Decomposer::run_whole {
    make door(3) when Err("an array of length 3 reached code compiled for arrays of length 4")
    break door(4) when Err("an array of length 3 reached code compiled for arrays of length 4")
}

seed Decomposer::rebuild_whole {
    make entry_replaced_by("1099511627776")
    break entry_replaced_by("4")
}
