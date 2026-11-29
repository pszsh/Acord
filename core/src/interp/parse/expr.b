```rust
fn parsed(source: &str) -> Result<Vec<Stmt>, String> {
    crate::interp::parse_program(source).map_err(|d| d.message)
}

fn named(name: &str) -> Box<Expr> {
    Box::new(Expr::Ident(name.to_string()))
}

fn masked_against_zero(source: &str) -> Result<bool, String> {
    let masked = Expr::BinOp(Op::BitAnd, named("x"), named("mask"));
    Ok(parsed(source)? == vec![Stmt::ExprStmt(Expr::BinOp(Op::Eq, Box::new(masked), Box::new(Expr::Num(0.0))))])
}

fn closure_body_or_one(source: &str) -> Result<bool, String> {
    let body = match parsed(source)?.as_slice() {
        [Stmt::ExprStmt(Expr::Call(_, args))] => match args.as_slice() {
            [Expr::Lambda(def)] => def.body.clone(),
            other => return Err(format!("{source}: the argument is {other:?}, not one closure")),
        },
        other => return Err(format!("{source}: parsed as {other:?}, not one call")),
    };
    Ok(body == vec![Stmt::Return(Expr::BinOp(Op::BitOr, named("x"), Box::new(Expr::Num(1.0))))])
}

fn turbofish_types(source: &str) -> Result<Vec<String>, String> {
    match parsed(source)?.as_slice() {
        [Stmt::ExprStmt(Expr::Path { type_args, .. })] => Ok(type_args.clone()),
        other => Err(format!("{source}: parsed as {other:?}, not one path")),
    }
}
```

seed Parser::parse_bit_or {
    make masked_against_zero("x & mask == 0")
    break masked_against_zero("x && mask == 0")
}

seed Parser::parse_bit_or {
    make closure_body_or_one("f(|x| x | 1)")
    break closure_body_or_one("f(|x| x || 1)")
}

seed Parser::parse_type_args {
    make turbofish_types("crate::f::<Vec<Vec<i64>>>(1)") when ["Vec<Vec<i64>>"]
    break turbofish_types("crate::f::<Vec<Vec<i64>>>>(1)") when ["Vec<Vec<i64>>"]
}
