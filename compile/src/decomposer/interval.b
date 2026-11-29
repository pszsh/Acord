```rust
use acord_core::interp::Stmt;

pub(crate) fn spoken(i: Interval) -> String {
    let span = match (i.least, i.most) {
        (Some(a), Some(b)) => format!("{a} to {b}"),
        (Some(a), None) => format!("{a} up"),
        (None, Some(b)) => format!("up to {b}"),
        (None, None) => "any number".to_string(),
    };
    match i.modulus {
        0 => span,
        1 => format!("{span}, whole"),
        m => format!("{span}, {} mod {m}", i.residue),
    }
}

fn moved_part_way(step: &str) -> Result<Option<Interval>, String> {
    let source = format!("fn f(x, y, r) {{\n    return {step}\n}}\n");
    let program = acord_core::interp::parse_program(&source).map_err(|d| d.message)?;
    let Some(Stmt::FnDef { body, .. }) = program.first() else { return Err(format!("{source:?} opens with no function")) };
    let Some(Stmt::Return(e)) = body.first() else { return Err(format!("{source:?} returns nothing")) };
    Ok(toward(e, &mut |term| match term {
        Expr::Ident(name) if name == "x" || name == "y" => Interval::between(0, 32768),
        Expr::BinOp(Op::Pow, _, _) => Interval::between(1, 1 << 62),
        other => literal(other).map_or_else(Interval::default, Interval::exactly),
    }))
}

fn moved(step: &str) -> Result<String, String> {
    Ok(moved_part_way(step)?.map_or_else(|| "nothing".to_string(), spoken))
}
```

seed toward {
    make moved("x + floor((32768 - x) / 2^r)") when "0 to 32768"
    break moved("x + floor((32768 - y) / 2^r)") when "0 to 32768"
}
