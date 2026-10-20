use crate::eval::evaluate_document;
use crate::interp::*;

fn shown(doc: &str) -> Vec<String> {
    evaluate_document(doc).results.into_iter().map(|r| r.result).collect()
}

fn last_block(blocks: &[&str]) -> String {
    let mut i = Interpreter::new();
    let (last, earlier) = blocks.split_last().expect("at least one block");
    for block in earlier {
        i.exec(block).expect("an earlier block runs");
    }
    match i.exec(last) {
        Ok(_) => "ran".to_string(),
        Err(e) => e.to_string(),
    }
}

#[test]
fn a_constant_reads_like_a_let_at_the_top_and_inside_a_function() {
    let doc = "const K1: f64 = 2.34;\nfn scaled(n: f64) -> f64 {\n    const K2: f64 = 2.75;\n    K1 * n + K2\n}\n/= K1 * 2\n/= scaled(2)";
    assert_eq!(shown(doc), ["4.68", "7.43"]);
}

#[test]
fn a_constant_refuses_every_write_and_second_binding() {
    let assigned = "cannot assign to constant 'K'";
    let bound = "'K' is a constant and cannot be bound again";
    let refused = [
        last_block(&["const K = 1\nK = 2"]),
        last_block(&["const K = 1", "K = 2"]),
        last_block(&["const K = [1, 2]\nK[0] = 5"]),
        last_block(&["fn f() {\n    const K = 1\n    K = 2\n    return K\n}"]),
        last_block(&["const K = 1\nlet K = 2"]),
        last_block(&["const K = 1\nconst K = 2"]),
        last_block(&["const K = 1\nfor K in [1] { }"]),
        last_block(&["const K = 1", "fn f(K) { return K }"]),
    ];
    assert_eq!(refused, [assigned, assigned, assigned, assigned, bound, bound, bound, bound]);
}

#[test]
fn the_same_writes_to_a_let_run_and_a_function_constant_stays_in_its_function() {
    let ran = [
        last_block(&["let K = 1\nK = 2"]),
        last_block(&["let K = 1", "K = 2"]),
        last_block(&["let K = [1, 2]\nK[0] = 5"]),
        last_block(&["let K = 1\nlet K = 2"]),
        last_block(&["fn f() {\n    const K = 1\n    return K\n}\nlet K = 3"]),
        last_block(&["fn f() {\n    const K = 1\n    return K\n}\nf()", "let K = 3"]),
    ];
    assert_eq!(ran, ["ran"; 6]);
    assert_eq!(shown("fn f() {\n    const K = 1\n    return K\n}\nlet K = 3\n/= K + f()"), ["4"]);
}

#[test]
fn a_constant_is_written_back_as_one() {
    let doc = "fn area(r) {\n    const K: f64 = 3\n    return K * r * r\n}\n/= area.spit()";
    assert_eq!(shown(doc), ["fn area(r) {\n    const K: f64 = 3\n    return K * r * r\n}"]);
}
