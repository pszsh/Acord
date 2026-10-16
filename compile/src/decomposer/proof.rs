use acord_core::eval::{evaluate_document, DocumentResult};
use acord_core::interp::limits::Limits;
use acord_core::interp::Interpreter;

use super::{run_cord, Decomposer};

fn outcome(result: &DocumentResult) -> Vec<Result<String, String>> {
    let mut lines: Vec<(usize, Result<String, String>)> = result
        .results
        .iter()
        .map(|r| (r.line, Ok(r.result.clone())))
        .chain(result.errors.iter().map(|e| (e.line, Err(e.error.clone()))))
        .collect();
    lines.sort_by_key(|(line, _)| *line);
    lines.into_iter().map(|(_, out)| out).collect()
}

fn proven(program: &str, calls: &[&str]) -> Vec<Result<String, String>> {
    let stmts = Interpreter::new().parse_program_for_compile(program).expect("the program parses");
    let jit = Decomposer::build(stmts.clone(), Limits::default()).expect("the jit builds");
    assert_eq!(jit.uncompiled(&stmts), Vec::<String>::new());
    let evals: Vec<String> = calls.iter().map(|c| format!("/= {c}")).collect();
    let text = format!("{program}\n{}", evals.join("\n"));
    let compiled = outcome(&run_cord(&mut Interpreter::new(), &text).expect("the program runs"));
    assert_eq!(compiled, outcome(&evaluate_document(&text)));
    compiled
}

fn ok(values: &[&str]) -> Vec<Result<String, String>> {
    values.iter().map(|v| Ok(v.to_string())).collect()
}

#[test]
fn builtins_and_function_values() {
    let program = "fn dbl(x) {\n    return x * 2\n}\nfn add(a, b) {\n    return a + b\n}\nfn scalars() {\n    let arr = [1, 2, 3, 4]\n    return sum(arr) + sqrt(16) + cos(0)\n}\nfn doubled() {\n    let arr = [1, 2, 3]\n    return map(arr, dbl)\n}\nfn folded() {\n    let arr = [1, 2, 3, 4]\n    return fold(arr, 0, add)\n}\nfn pushed() {\n    let a = [1]\n    return push(a, 2)\n}\nfn pi_val() {\n    return pi\n}";
    let calls = ["scalars()", "doubled()", "folded()", "pushed()", "pi_val()"];
    assert_eq!(proven(program, &calls), ok(&["15", "[2, 4, 6]", "10", "[1, 2]", "3.1415926536"]));
}

#[test]
fn tails_and_typed_structs() {
    let program = "Struct Box { w, h }\nimpl Box {\n    fn area(self) {\n        self.w * self.h\n    }\n}\nfn double(x) {\n    x * 2\n}\nfn sign(x) {\n    if x < 0 {\n        -1\n    } else {\n        1\n    }\n}\nfn note(x) {\n    let d = x\n}\nfn boxed(w, h) {\n    let b: Box = {w: w, h: h}\n    b.area()\n}";
    let calls = ["double(21)", "sign(-5)", "sign(5)", "note(3)", "boxed(3, 4)"];
    assert_eq!(proven(program, &calls), ok(&["42", "-1", "1", "12"]));
}

#[test]
fn units_rings_and_closures() {
    let program = "enable spice\nenable ring\nfn sq(x) {\n    return x * x\n}\nfn voltage() {\n    let v = 5V\n    let i = 2A\n    return v * i\n}\nfn ringo() {\n    let r = ring(3)\n    let filled = r.push([1, 2, 3, 4].map(sq))\n    return peek(filled)\n}\nfn mapped() {\n    return map([1, 4, 9], sqrt)\n}\nfn lambdas() {\n    return [1, 2, 3].iter().filter(|n| n > 1).map(|n| n * 10)\n}\nfn capturing() {\n    let lim = 1\n    return [1, 2, 3].filter(|n| n > lim)\n}\nfn bound_closure() {\n    let g = |n| n * 2\n    return g(5)\n}";
    let calls = ["voltage()", "ringo()", "mapped()", "lambdas()", "capturing()", "bound_closure()"];
    let refused = "ring buffer push of 4 items exceeds volume 3, pick a wider buffer or split the run";
    let want = vec![
        Ok("10 V·A".to_string()),
        Err(refused.to_string()),
        Ok("[1, 2, 3]".to_string()),
        Ok("[20, 30]".to_string()),
        Ok("[2, 3]".to_string()),
        Ok("10".to_string()),
    ];
    assert_eq!(proven(program, &calls), want);
}

#[test]
fn operator_overloads_and_path_assignment() {
    let program = "impl Vec2 {\n    fn new(x, y) {\n        return {__type: \"Vec2\", x: x, y: y}\n    }\n    fn add(self, other) {\n        return Vec2::new(self.x + other.x, self.y + other.y)\n    }\n    fn len2(self) {\n        return self.x * self.x + self.y * self.y\n    }\n}\nlet a = Vec2::new(1, 2)\nlet b = Vec2::new(3, 4)\nlet c = a + b\nlet p = {x: 1, y: 2}\np.x = 10\nlet arr = [1, 2, 3]\narr[1] = 20\nlet node = {pose: {pos: {x: 0}}}\nnode.pose.pos.x = 5";
    let calls = ["c.x", "c.y", "a.len2()", "p.x", "arr[1]", "node.pose.pos.x"];
    assert_eq!(proven(program, &calls), ok(&["4", "6", "5", "10", "20", "5"]));
}

#[test]
fn the_exact_tower() {
    let program = "enable bignum\nfn big_pow() {\n    return big(2) ^ 100\n}\nfn exact() {\n    return rational(1, 3) + rational(1, 6)\n}\nfn cmp() {\n    return big(5) == 5\n}\nfn root2() {\n    return sqrt(big(2))\n}\nfn cmul() {\n    return (big(1);;big(2)) * (big(3);;big(4))\n}";
    let calls = ["big_pow()", "exact()", "cmp()", "root2()", "cmul()"];
    let root2 = "1.4142135623730950488016887242096980785696718753769480731766797379907324784621070388503875343276415727350138462309122970249248361";
    assert_eq!(proven(program, &calls), ok(&["1267650600228229401496703205376", "1/2", "true", root2, "-5+10i"]));
}

const SOURCES: &[&str] = &[
    "fn etc(n \\\\ position to reach \\\\, i \\\\ start \\\\) {\n    n + i\n}",
    "fn etc(n) {\n    let pos = n * 2 \\\\ doubled \\\\\n    pos + 1\n}",
    "fn etc(n \\\\ start \\\\) {\n    return n * 2 \\\\ twice the start \\\\\n}",
    "fn area(w, h) {\n    w * h\n}",
    "Struct P { x }\nimpl P {\n    fn get(self) {\n        self.x\n    }\n}",
    "fn f() {\n    return [1, 2].map(|n| n;;0)\n}",
    "fn add(a, b) {\n    return a + b\n}",
    "fn double(x) {\n    return x * 2\n}\nlet r = double(5)",
    "impl Vec2 {\n    fn new(x, y) {\n        return {__type: \"Vec2\", x: x, y: y}\n    }\n    fn add(self, other) {\n        return Vec2::new(self.x + other.x, self.y + other.y)\n    }\n}",
];

fn uncompiled(program: &str) -> Vec<String> {
    let stmts = Interpreter::new().parse_program_for_compile(program).expect("the program parses");
    Decomposer::build(stmts.clone(), Limits::default()).expect("the jit builds").uncompiled(&stmts)
}

#[test]
fn every_function_in_these_sources_compiles() {
    for program in SOURCES {
        assert_eq!((*program, uncompiled(program)), (*program, Vec::<String>::new()));
    }
}

#[test]
fn a_function_left_to_the_interpreter_is_seen() {
    let program = "fn f(x) {\n    fn g() {\n        return x\n    }\n    return g()\n}";
    assert_eq!(uncompiled(program), vec!["f".to_string()]);
}
