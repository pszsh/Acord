```rust
fn negation(source: &str) -> Result<String, String> {
    match parse_program(source).map_err(|d| d.message)?.first() {
        Some(Stmt::Let(_, _, Expr::UnaryOp(op, _))) => Ok(format!("{op:?}")),
        Some(Stmt::Let(_, _, Expr::BinOp(_, _, right))) => match &**right {
            Expr::UnaryOp(op, _) => Ok(format!("{op:?}")),
            other => Err(format!("{source}: the right side is {other:?}, not a negation")),
        },
        other => Err(format!("{source}: begins with {other:?}, not a let")),
    }
}

fn shown(program: &str) -> Result<String, String> {
    crate::interp::__sapling::shown_after(program, "m")
}

fn evaluated_after(program: &str, line: &str) -> Result<String, String> {
    let mut interp = crate::interp::Interpreter::new();
    interp.exec(program).map_err(|d| d.message)?;
    interp.eval(line).map(|v| v.display()).map_err(|d| d.message)
}
```

seed Parser::ends_in_semicolon {
    make negation("let m = !x;") when "BitNot"
    break negation("let m = !x") when "BitNot"

    seed owes_an_operand {
        make negation("let m = 1 +\n    !x;") when "BitNot"
        break negation("let m = 1 + !x\nlet n = 2;") when "BitNot"
    }

    seed Parser::ends_in_semicolon {
        make negation("let m = not x;") when "Not"
        break negation("let m = !x;") when "Not"
    }

    seed Parser::ends_in_semicolon {
        make shown("let m = 5 ^ 3;") when "6"
        break shown("let m = 5 ^ 3") when "6"

        seed Parser::ends_in_semicolon {
            make shown("let m = 1 + 2 ^ 3;") when "0"
            break shown("let m = 1 + (2 ^ 3);") when "0"
        }

        seed Parser::parse_line_expr {
            make evaluated_after("", "5 ^ 3;") when "6"
            break evaluated_after("", "5 ^ 3") when "6"

            seed Parser::parse_line_expr {
                make evaluated_after("let y = 1", "y = 3") when Err("unexpected token: `=`")
                break evaluated_after("let y = 1", "y == 3") when Err("unexpected token: `=`")
            }
        }
    }
}

seed Parser::on_this_line {
    make shown("let m = 7.0 / 2;") when "3.5"
    break shown("let m = 7 / 2;") when "3.5"

    seed Parser::on_this_line {
        make shown("let x = 7.0;\nlet m = x / 2;") when "3.5"
        break shown("let x = 7.0;\nlet x = 7;\nlet m = x / 2;") when "3.5"

        seed Parser::on_this_line {
            make shown("fn h(x: f64) -> f64 { return x / 2; }\nlet m = h(7);") when "3.5"
            break shown("fn h(x: int) -> f64 { return x / 2; }\nlet m = h(7);") when "3.5"
        }

        seed Parser::on_this_line {
            make shown("let m = (pi - pi + 7) / 2;") when "3.5"
            break shown("let pi = 0;\nlet m = (pi - pi + 7) / 2;") when "3.5"
        }

        seed Parser::parse_line_expr {
            make evaluated_after("let f = 7.0;", "f / 2;") when "3.5"
            break evaluated_after("let f = 7;", "f / 2;") when "3.5"
        }
    }

    seed Parser::on_this_line {
        make shown("fn seven() -> f64 { return 7; }\nlet m = seven() / 2;") when "3.5"
        break shown("fn seven() -> int { return 7; }\nlet m = seven() / 2;") when "3.5"
    }

    seed Parser::on_this_line {
        make shown("struct P { x: f64 }\nlet p: P = {x: 7};\nlet m = p.x / 2;") when "3.5"
        break shown("struct P { x: int }\nlet p: P = {x: 7};\nlet m = p.x / 2;") when "3.5"
    }

    seed Parser::on_this_line {
        make shown("let m = len([1.5, 2.5, 3.5]) / 2;") when "1"
        break shown("let m = len([1.5, 2.5, 3.5]) / 2.0;") when "1"
    }

    seed Parser::on_this_line {
        make shown("let m = sqrt(49) / 2;") when "3.5"
        break shown("fn sqrt(x) { return x; }\nlet m = sqrt(7) / 2;") when "3.5"

        seed Parser::on_this_line {
            make shown("let m = abs(-7.0) / 2;") when "3.5"
            break shown("let m = abs(-7) / 2;") when "3.5"
        }
    }
}
