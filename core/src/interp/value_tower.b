```rust
fn bits(op: &str, a: f64, b: f64) -> Result<String, String> {
    let op = match op {
        "<<" => Op::Shl,
        ">>" => Op::Shr,
        "&" => Op::BitAnd,
        "|" => Op::BitOr,
        other => return Err(format!("{other} is no bitwise operator")),
    };
    bitwise(op, &Value::Number(a), &Value::Number(b)).map(|v| v.display())
}

fn shifted_then_or(shift: f64, or: f64) -> Result<String, String> {
    let shifted = bitwise(Op::Shl, &Value::Number(1.0), &Value::Number(shift))?;
    bitwise(Op::BitOr, &shifted, &Value::Number(or)).map(|v| v.display())
}

fn shown(program: &str) -> Result<String, String> {
    crate::interp::__sapling::shown_after(program, "m")
}
```

seed bitwise {
    make bits(">>", -7, 1) when "-4"
    break bits(">>", -7, 1) when "-3"
}

seed bitwise {
    make shifted_then_or(60, 1) when "1152921504606846977"
    break shifted_then_or(60, 1) when "1152921504606846976"
}

seed bitwise {
    make bits("&", -8, 255) when "248"
    break bits("&", -8, 255) when "8"
}

seed bitwise {
    make bits("&", 1.5, 1) when Err("`&` needs whole numbers, not 1.5")
    break bits("&", 2, 1) when Err("`&` needs whole numbers, not 2")
}

seed bitwise {
    make bits("<<", 1, -1) when Err("cannot shift by -1: a shift is a whole number from 0 up")
    break bits("<<", 1, 0) when Err("cannot shift by 0: a shift is a whole number from 0 up")
}

seed rust_not {
    make shown("let m = !5;") when "-6"
    break shown("let m = !5") when "-6"
}

seed rust_not {
    make shown("let m = !1.5;") when Err("`!` on a line ending in `;` needs a bool or a whole number, not 1.5")
    break shown("let m = !true;") when Err("`!` on a line ending in `;` needs a bool or a whole number, not true")
}

seed rust_quotient {
    make shown("let m = -7 / 2;") when "-3"
    break shown("let m = -7 / 2") when "-3"
}

seed rust_quotient {
    make shown("let m = 7 / 0;") when Err("division by zero")
    break shown("let m = 7 / 1;") when Err("division by zero")
}
