use acord_compile::Decomposer;
use acord_core::interp::parse_program;
use acord_core::interp::Interpreter;
use std::rc::Rc;
use std::time::Instant;

fn run(src: &str) -> (String, f64) {
    let d = Decomposer::build(parse_program(src).expect("parse")).ok().map(Rc::new);
    let mut it = Interpreter::new();
    if let Some(j) = &d {
        it.set_compiled_dispatch(j.clone());
    }
    let t = Instant::now();
    let r = it.exec(src);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    let out = match r {
        Ok(Some(v)) => v.display(),
        Ok(None) => "(void)".into(),
        Err(e) => format!("ERR: {e}"),
    };
    (out, ms)
}

fn case(name: &str, src: &str, want: &str) {
    let (got, ms) = run(src);
    let verdict = if got == want { "ok  " } else { "FAIL" };
    println!("{verdict} {name:<44} {ms:>8.3} ms  got {got:<14} want {want}");
}

const FIB: &str = "fn fib(n) {\n if (n < 2) { return n }\n return fib(n - 1) + fib(n - 2)\n}\n";

fn main() {
    println!("memoisation safety — every case must give the right answer\n");

    case("pure fib(30), memoisable", &format!("{FIB}fib(30)\n"), "832040");

    case(
        "reads a global that changes between calls",
        "let g = 10\nfn f(n) { return n + g }\nlet a = f(1)\ng = 20\nlet b = f(1)\na * 1000 + b\n",
        "11021",
    );

    case(
        "function redefined between calls",
        "fn f(n) { return n * 2 }\nlet a = f(5)\nfn f(n) { return n * 3 }\nlet b = f(5)\na * 1000 + b\n",
        "10015",
    );

    case(
        "redefinition seen through a caller",
        "fn f(n) { return n * 2 }\nfn g(n) { return f(n) + 1 }\nlet a = g(5)\nfn f(n) { return n * 3 }\nlet b = g(5)\na * 1000 + b\n",
        "11016",
    );

    case(
        "redefined tree-recursive function",
        "fn h(n) {\n if (n < 2) { return n }\n return h(n - 1) + h(n - 2)\n}\nlet a = h(10)\nfn h(n) {\n if (n < 2) { return n * 10 }\n return h(n - 1) + h(n - 2)\n}\nlet b = h(10)\na * 1000 + b\n",
        "55550",
    );

    case(
        "same args, global changed, recursive",
        "let k = 1\nfn r(n) { if (n < 1) { return k } return r(n - 1) + k }\nlet a = r(3)\nk = 10\nlet b = r(3)\na * 1000 + b\n",
        "4040",
    );

    case(
        "arg shadows a global of the same name",
        "let n = 100\nfn f(n) { return n }\nlet a = f(1)\nlet b = f(2)\na * 1000 + b\n",
        "1002",
    );

    println!();
    println!("-- speed: memoisable vs not, both must be correct --");

    let (o1, t1) = run(&format!("{FIB}fib(30)\n"));
    println!("pure fib(30)                   {t1:>9.4} ms  -> {o1}");

    let impure = "let g = 1\nfn f(n) {\n if (n < 2) { return n * g }\n return f(n - 1) + f(n - 2)\n}\nf(30)\n";
    let (o2, t2) = run(impure);
    println!("fib(30) whose base reads a global {t2:>7.4} ms  -> {o2}");

    let distinct = "fn c(n) {\n let x = n\n let s = 0\n while (x > 1) {\n if (x % 2 == 0) { x = x / 2 } else { x = 3 * x + 1 }\n s = s + 1\n }\n return s\n}\nfn d(k) {\n let t = 0\n let i = 1\n while (i < k) { t = t + c(i) i = i + 1 }\n return t\n}\nd(100000)\n";
    let (o3, t3) = run(distinct);
    println!("100k distinct args (collatz)   {t3:>9.4} ms  -> {o3}");
}
