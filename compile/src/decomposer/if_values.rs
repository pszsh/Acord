use std::rc::Rc;

use acord_core::interp::limits::Limits;
use acord_core::interp::{parse_program, CompiledDispatch, Expr, Interpreter, Stmt};

pub(super) fn as_statements(stmts: &mut [Stmt]) {
    for s in stmts.iter_mut() {
        match s {
            Stmt::FnDef { body, .. } | Stmt::While(_, body) | Stmt::ForLoop(_, _, body) => as_statements(body),
            Stmt::IfElse(_, then, other) => {
                as_statements(then);
                if let Some(other) = other {
                    as_statements(other);
                }
            }
            Stmt::ImplBlock { methods, .. } => as_statements(methods),
            _ => {}
        }
        if let Some(branched) = lifted(s) {
            *s = branched;
        }
    }
}

fn lifted(s: &Stmt) -> Option<Stmt> {
    let (value, sink): (&Expr, Box<dyn Fn(Expr) -> Stmt + '_>) = match s {
        Stmt::Let(name, ann, e) => (e, Box::new(move |v| Stmt::Let(name.clone(), ann.clone(), v))),
        Stmt::Assign(name, e) => (e, Box::new(move |v| Stmt::Assign(name.clone(), v))),
        Stmt::Return(e) => (e, Box::new(Stmt::Return)),
        Stmt::ExprStmt(e) => (e, Box::new(Stmt::ExprStmt)),
        _ => return None,
    };
    let Expr::If(cond, then, other) = value else { return None };
    Some(Stmt::IfElse((**cond).clone(), sunk(then, &*sink)?, Some(sunk(other, &*sink)?)))
}

fn sunk(body: &[Stmt], sink: &dyn Fn(Expr) -> Stmt) -> Option<Vec<Stmt>> {
    let (last, rest) = body.split_last()?;
    let tail = match last {
        Stmt::ExprStmt(value) => {
            let carried = sink(value.clone());
            lifted(&carried).unwrap_or(carried)
        }
        Stmt::IfElse(cond, then, Some(other)) => Stmt::IfElse(cond.clone(), sunk(then, sink)?, Some(sunk(other, sink)?)),
        Stmt::Return(_) => last.clone(),
        _ => return None,
    };
    let mut out = rest.to_vec();
    as_statements(&mut out);
    out.push(tail);
    Some(out)
}

type Answers = (Vec<String>, Vec<String>, Vec<(Option<String>, String)>);

fn answered(source: &str) -> Result<Answers, String> {
    let jit = Rc::new(super::engine::Decomposer::build(parse_program(source).map_err(|d| d.message)?, Limits::default())?);
    let mut compiled = Interpreter::new();
    compiled.exec(source).map_err(|d| d.message)?;
    compiled.set_compiled_dispatch(jit.clone());
    let mut interpreted = Interpreter::new();
    interpreted.exec(source).map_err(|d| d.message)?;
    let mut by_jit = Vec::new();
    let mut by_interpreter = Vec::new();
    for x in ["-3", "0", "4"] {
        by_jit.push(compiled.eval(&format!("sign({x})")).map_err(|d| d.message)?.display());
        by_interpreter.push(interpreted.eval(&format!("sign({x})")).map_err(|d| d.message)?.display());
    }
    let types = jit.compiled_types(&compiled, "sign").into_iter().map(|t| (t.vars.get("s").cloned(), t.returns)).collect();
    Ok((by_jit, by_interpreter, types))
}

fn tens() -> Vec<String> {
    ["-10", "0", "10"].map(str::to_string).to_vec()
}

fn typed_tens() -> Result<Answers, String> {
    Ok((tens(), tens(), vec![(Some("a64".to_string()), "a64".to_string())]))
}

fn is(got: Result<Answers, String>, wanted: Result<Answers, String>, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

#[sapling::seed(as_statements)]
fn a_let_of_an_if_chain_compiles_typed_and_answers_as_the_interpreter_does() -> Result<(), String> {
    is(
        answered("fn sign(x) {\n    let s = if (x < 0) { -1 } else if (x == 0) { 0 } else { 1 }\n    return s * 10\n}"),
        typed_tens(),
        "sign(-3), sign(0) and sign(4) compiled, interpreted, and the types compiled",
    )
}

#[sapling::breaks(a_let_of_an_if_chain_compiles_typed_and_answers_as_the_interpreter_does)]
fn an_if_inside_an_operand_is_not_compiled() -> Result<(), String> {
    is(
        answered("fn sign(x) {\n    let s = 10 * if (x < 0) { -1 } else if (x == 0) { 0 } else { 1 }\n    return s\n}"),
        typed_tens(),
        "sign with its if inside a product",
    )
}
