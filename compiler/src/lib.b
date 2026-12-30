seed crate::evaluated as evaluated {
    make evaluated("shown", "fn main() {\n    let x = 4\n    /= x * 3\n}\n").unwrap_or_else(|why| vec![why]) when ["3: 12"]
    break evaluated("shown", "fn main() {\n    let x = 4\n    /= x * 3 + 1\n}\n").unwrap_or_else(|why| vec![why]) when ["3: 12"]
}

seed crate::evaluated as evaluated {
    make evaluated("constant", "const K = 2 * 1.5\nfn main() {\n    /= K + 1\n}\n").unwrap_or_else(|why| vec![why]) when ["3: 4"]
    break evaluated("constant", "const K: i64 = 3\nfn main() {\n    let half = 0.5\n    /= K + half\n}\n").unwrap_or_else(|why| vec![why]) when ["4: 3.5"]

    make evaluated("field", "struct P {\n    l,\n    c\n    n: a64\n}\nfn main() {\n    let p = P { l: 3, c: 0.5, n: 7 }\n    /= p.l * p.c\n    /= p.n\n}\n").unwrap_or_else(|why| vec![why]) when ["8: 1.5", "9: 7"]
    break evaluated("field", "struct P {\n    l,\n    c\n    n: a64\n}\nfn main() {\n    let p = P { l: 3, c: 0.5, n: \"7\" }\n    /= p.l * p.c\n    /= p.n\n}\n").unwrap_or_else(|why| vec![why]) when ["8: 1.5", "9: 7"]

    make evaluated("pattern", "fn main() {\n    let x: a64 = 3\n    /= match x {\n        1 => \"one\",\n        3.0 => \"three\",\n        _ => \"other\",\n    }\n}\n").unwrap_or_else(|why| vec![why]) when ["3: three"]
    break evaluated("pattern", "fn main() {\n    let x: a64 = 3\n    /= match x {\n        1 => \"one\",\n        3.5 => \"three\",\n        _ => \"other\",\n    }\n}\n").unwrap_or_else(|why| vec![why]) when ["3: three"]
}

seed crate::evaluated as evaluated {
    make evaluated("matched", "fn main() {\n    let n: i64 = 3\n    /= match n { 1 => \"one\", 3 => \"three\", _ => \"other\" }\n}\n").unwrap_or_else(|why| vec![why]) when ["3: three"]
    break evaluated("matched", "fn main() {\n    let n: i64 = 3\n    /= match n { 1 => \"one\", 3.0 => \"three\", _ => \"other\" }\n}\n").unwrap_or_else(|why| vec![why]) when ["3: three"]

    make evaluated("banded", "fn main() {\n    let t: a64 = 9.75\n    /= match t { 0..=9.5 => \"cold\", 9.5..25 => \"mild\", _ => \"other\" }\n}\n").unwrap_or_else(|why| vec![why]) when ["3: mild"]
    break evaluated("banded", "fn main() {\n    let t: a64 = 25\n    /= match t { 0..=9.5 => \"cold\", 9.5..25 => \"mild\", _ => \"other\" }\n}\n").unwrap_or_else(|why| vec![why]) when ["3: mild"]
}

seed crate::evaluated as evaluated {
    make evaluated("indexed", "enable f64\nfn main() {\n    let a: [u8; 3] = [10, 20, 30]\n    let mut sum: i64 = 0\n    for i in 0..3 { sum += a[i] as i64 }\n    /= sum\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 60"]
    break evaluated("indexed", "enable f64\nfn main() {\n    let a: [u8; 3] = [10, 20, 30]\n    let mut sum: i64 = 0\n    for i in 0..3i64 { sum += a[i] as i64 }\n    /= sum\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 60"]

    make evaluated("branched", "enable f64\nfn main() {\n    let n: i64 = 9\n    /= if n > 20 { 0 } else { n }\n}\n").unwrap_or_else(|why| vec![why]) when ["4: 9"]
    break evaluated("branched", "enable f64\nfn main() {\n    let n: i64 = 9\n    /= if n > 20 { 0.5 } else { n }\n}\n").unwrap_or_else(|why| vec![why]) when ["4: 9"]

    make evaluated("masked", "enable f64\nfn main() {\n    let bits: u8 = 5\n    let state: u32 = 65535\n    /= state & ((1 << bits) - 1)\n}\n").unwrap_or_else(|why| vec![why]) when ["5: 31"]
    break evaluated("masked", "enable f64\nfn main() {\n    let bits: u8 = 5\n    let state: u32 = 65535\n    /= state & ((1u8 << bits) - 1)\n}\n").unwrap_or_else(|why| vec![why]) when ["5: 31"]

    make evaluated("cast-line", "enable f64\nfn halves(n: i64) -> Vec<f64> {\n    let half = 1.0 / n as f64\n    (0..n).map(|i| half * i as f64).collect()\n}\nfn main() {\n    /= halves(2)\n}\n").unwrap_or_else(|why| vec![why]) when ["7: [0.0, 0.5]"]
    break evaluated("cast-line", "enable f64\nfn halves(n: i64) -> Vec<f64> {\n    let half = 1.0 / n as f64 (0..n).map(|i| half * i as f64).collect()\n}\nfn main() {\n    /= halves(2)\n}\n").unwrap_or_else(|why| vec![why]) when ["7: [0.0, 0.5]"]

    make evaluated("branch-operand", "enable f64\nfn main() {\n    let seed: u32 = 1\n    /= seed xor if seed > 3 { 8 } else { 4 }\n}\n").unwrap_or_else(|why| vec![why]) when ["4: 5"]
    break evaluated("branch-operand", "enable f64\nfn main() {\n    let seed: u32 = 1\n    /= seed xor if seed > 3 { 8 } else { 4.5 }\n}\n").unwrap_or_else(|why| vec![why]) when ["4: 5"]

    make evaluated("borrowed", "enable f64\nstruct Edges<'a, N> { left: &'a [N] }\nfn first<N: Copy>(edges: &Edges<N>, out: &mut [N]) {\n    out[0] = edges.left[0]\n}\nfn main() {\n    let mut out: [i64; 1] = [0]\n    first(&Edges { left: &[7i64] }, &mut out)\n    /= out[0]\n}\n").unwrap_or_else(|why| vec![why]) when ["9: 7"]
    break evaluated("borrowed", "enable f64\nstruct Edges<'a, N> { left: &'a [N] }\nfn first<N: Copy>(edges: &Edges<N>, out: &[N]) {\n    out[0] = edges.left[0]\n}\nfn main() {\n    let mut out: [i64; 1] = [0]\n    first(&Edges { left: &[7i64] }, &mut out)\n    /= out[0]\n}\n").unwrap_or_else(|why| vec![why]) when ["9: 7"]
}

seed crate::evaluated as counted {
    make counted("counter", "enable dynamic\nfn main() {\n    let a = [10, 20, 30]\n    let mut t = 0\n    for i in 0..3 { t += a[i] * i }\n    /= t\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 80"]
    break counted("counter", "enable dynamic\nfn main() {\n    let a = [10, 20, 30]\n    let mut t = 0\n    for i in 0.5..3 { t += a[i] * i }\n    /= t\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 80"]

    make counted("counter-len", "enable dynamic\nfn main() {\n    let a = [10, 20, 30]\n    let mut t = 0\n    for i in 0..a.len() { t += i / 2 }\n    /= t\n    /= t / a.len()\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 1.5", "7: 0.5"]
    break counted("counter-len", "enable dynamic\nfn main() {\n    let a = [10, 20, 30]\n    let mut t = 0\n    for i in 0usize..a.len() { t += i / 2 }\n    /= t\n    /= t / a.len()\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 1.5", "7: 0.5"]

    make counted("counter-get", "enable dynamic\nfn main() {\n    let a = [10, 20, 30]\n    for i in 1..2 {\n        /= a.get(i).unwrap()\n        /= a[a.len() - 1 - i]\n    }\n}\n").unwrap_or_else(|why| vec![why]) when ["5: 20", "6: 20"]
    break counted("counter-get", "enable dynamic\nfn main() {\n    let a = [10, 20, 30]\n    for i in 2..3 {\n        /= a.get(i).unwrap()\n        /= a[a.len() - 1 - i]\n    }\n}\n").unwrap_or_else(|why| vec![why]) when ["5: 20", "6: 20"]

    make counted("part-index", "enable dynamic\nfn main() {\n    let a = [10, 20, 30]\n    let k = 5 / 2\n    /= a[k]\n}\n").unwrap_or_else(|why| vec![why]) when ["panicked: 2.5 is not a whole number"]
    break counted("part-index", "enable dynamic\nfn main() {\n    let a = [10, 20, 30]\n    let k = 4 / 2\n    /= a[k]\n}\n").unwrap_or_else(|why| vec![why]) when ["panicked: 2.5 is not a whole number"]
}

seed crate::evaluated as solved {
    make solved("solved", "fn scaled(gain, x) {\n    gain * x * x\n}\nfn main() {\n    let input = solve!(x, scaled)\n    /= input(36, 4)\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 3"]
    break solved("solved", "fn scaled(gain, x) {\n    gain * x * x\n}\nfn main() {\n    let input = solve!(gain, scaled)\n    /= input(36, 4)\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 3"]

    make solved("unnamed", "fn c(k) {\n    k - 273.15\n}\nfn main() {\n    let k = solve!(q, c)\n}\n").unwrap_or_else(|why| vec![why]) when ["5: `solve!` finds no parameter named `q`"]
    break solved("unnamed", "fn c(q) {\n    q - 273.15\n}\nfn main() {\n    let k = solve!(q, c)\n}\n").unwrap_or_else(|why| vec![why]) when ["5: `solve!` finds no parameter named `q`"]

    make solved("jumped", "fn step(x) {\n    if x < 3 { -1 } else { 1 }\n}\nfn main() {\n    let at = solve!(x, step)\n    /= at(0) > 0\n}\n").unwrap_or_else(|why| vec![why]) when ["panicked: solve! found no value that gives 0: the function jumps past it near 2.999999999999997"]
    break solved("jumped", "fn step(x) {\n    x - 3\n}\nfn main() {\n    let at = solve!(x, step)\n    /= at(0) > 0\n}\n").unwrap_or_else(|why| vec![why]) when ["panicked: solve! found no value that gives 0: the function jumps past it near 2.999999999999997"]
}

seed crate::compiler_bug as bug {
    make bug("{\"level\":\"error: internal compiler error\",\"message\":\"no type\",\"spans\":[]}\n").unwrap_or_default() when "compiler bug: no type"
    break bug("{\"level\":\"error\",\"message\":\"no type\",\"spans\":[]}\n").unwrap_or_default() when "compiler bug: no type"
}

seed crate::evaluated as evaluated {
    make evaluated("refused", "fn main() {\n    let x: i64 = \"four\"\n}\n").unwrap_or_else(|why| vec![why]) when ["2: mismatched types"]
    break evaluated("refused", "fn main() {\n    let x: i64 = 4\n}\n").unwrap_or_else(|why| vec![why]) when ["2: mismatched types"]
}

seed crate::evaluated as evaluated {
    make evaluated("panicked", "fn main() {\n    /= 1\n    let v: Vec<i64> = Vec::new()\n    /= v[0]\n}\n").unwrap_or_else(|why| vec![why]) when ["panicked: index out of bounds: the len is 0 but the index is 0"]
    break evaluated("panicked", "fn main() {\n    /= 1\n    let v: Vec<i64> = vec![5]\n    /= v[0]\n}\n").unwrap_or_else(|why| vec![why]) when ["panicked: index out of bounds: the len is 0 but the index is 0"]
}

seed crate::evaluated as evaluated {
    make evaluated("kinds", "trait Halving {\n    fn half(&self, x)\n}\n\nkind Whole for Halving {\n    fn half(x: i64) -> i64\n}\n\nkind Float for Halving {\n    fn half(x: f64) -> f64\n}\n\nstruct H\n\nimpl(Whole, Float) Halving for H {\n    fn half(&self, x) { x / 2 }\n}\n\nfn main() {\n    /= H.half::<Whole>(7)\n    /= H.half::<Float>(7.0)\n}\n").unwrap_or_else(|why| vec![why]) when ["20: 3", "21: 3.5"]
    break evaluated("kinds", "trait Halving {\n    fn half(&self, x)\n}\n\nkind Whole for Halving {\n    fn half(x: i64) -> i64\n}\n\nkind Float for Halving {\n    fn half(x: f64) -> f64\n}\n\nstruct H\n\nimpl(Whole, Float) Halving for H {\n    fn half(&self, x: f64) { x / 2 }\n}\n\nfn main() {\n    /= H.half::<Whole>(7)\n    /= H.half::<Float>(7.0)\n}\n").unwrap_or_else(|why| vec![why]) when ["20: 3", "21: 3.5"]
}

seed crate::evaluated as evaluated {
    make evaluated("kind-result", "trait Halving {\n    fn half(&self, x)\n}\n\nkind Whole for Halving {\n    fn half(x: i64)\n}\n\nstruct H\n\nimpl(Whole) Halving for H {\n    fn half(&self, x) { x / 2 }\n}\n\nfn main() {\n    /= H.half::<Whole>(7)\n}\n").unwrap_or_else(|why| vec![why]) when ["16: 3"]
    break evaluated("kind-result", "trait Halving {\n    fn half(&self, x)\n}\n\nkind Whole for Halving {\n    fn half(x: i64) -> ()\n}\n\nstruct H\n\nimpl(Whole) Halving for H {\n    fn half(&self, x) { x / 2 }\n}\n\nfn main() {\n    /= H.half::<Whole>(7)\n}\n").unwrap_or_else(|why| vec![why]) when ["16: 3"]
}

seed crate::beside_nesting as nested {
    make nested("crashed", 200000).unwrap_or_else(|why| vec![why]) when ["the compiler crashed on this note", "12", "15"]
    break nested("uncrashed", 20).unwrap_or_else(|why| vec![why]) when ["the compiler crashed on this note", "12", "15"]
}

seed crate::runs_after as rested {
    make rested("rested", 11).unwrap_or(true) when false
    break rested("rested", 1).unwrap_or(true) when false
}

seed crate::remembered_after as remembered {
    make remembered("remembered", "fn main() {\n    /= 3 * 4\n}\n", "fn main() {\n    /= 3 * 4\n}\n").unwrap_or_default() when ["12"]
    break remembered("remembered", "fn main() {\n    /= 3 * 4\n}\n", "fn main() {\n    /= 3 * 5\n}\n").unwrap_or_default() when ["12"]
}

seed crate::in_a_new_folder as fresh {
    make fresh("fresh", "fn main() {\n    /= 3 * 4\n}\n").unwrap_or_default() when (vec!["2: 12".to_string()], false)
    break fresh("fresh", "fn main() {\n    /= 3 * 5\n}\n").unwrap_or_default() when (vec!["2: 12".to_string()], false)
}

seed crate::evaluated as evaluated {
    make evaluated("units-through", "enable dynamic\nenable spice\nfn resonance(l, c) {\n    1 / (6.283185307179586 * (l * c).sqrt())\n}\nfn main() {\n    /= resonance(2.5H, 470pF)\n}\n").unwrap_or_else(|why| vec![why]) when ["7: 4.64302688418944kHz"]
    break evaluated("units-through", "enable dynamic\nenable spice\nfn resonance(l, c) {\n    1 / (6.283185307179586 * (l * c).sqrt())\n}\nfn main() {\n    /= resonance(2.5, 470p)\n}\n").unwrap_or_else(|why| vec![why]) when ["7: 4.64302688418944kHz"]
}

seed crate::evaluated as evaluated {
    make evaluated("units-differ", "enable spice\nfn main() {\n    /= 2F + 3H\n}\n").unwrap_or_else(|why| vec![why]) when ["3: mismatched types"]
    break evaluated("units-differ", "enable spice\nfn main() {\n    /= 2F + 3F\n}\n").unwrap_or_else(|why| vec![why]) when ["3: mismatched types"]
}

seed crate::evaluated as evaluated {
    make evaluated("units-bare", "enable spice\nfn main() {\n    /= 10 * 1000 * 1000\n}\n").unwrap_or_else(|why| vec![why]) when ["3: 10M"]
    break evaluated("units-bare", "fn main() {\n    /= 10 * 1000 * 1000\n}\n").unwrap_or_else(|why| vec![why]) when ["3: 10M"]
}

seed crate::evaluated as evaluated {
    make evaluated("units-solved", "enable dynamic\nenable spice\nfn divided(v, top, bottom) {\n    v * bottom / (top + bottom)\n}\nfn main() {\n    let upper = solve!(top, divided)\n    /= upper(4V, 12V, 1kR).round()\n}\n").unwrap_or_else(|why| vec![why]) when ["8: 2kΩ"]
    break evaluated("units-solved", "enable dynamic\nenable spice\nfn divided(v, top, bottom) {\n    v * bottom / (top + bottom)\n}\nfn main() {\n    let upper = solve!(top, divided)\n    /= upper(6V, 12V, 1kR).round()\n}\n").unwrap_or_else(|why| vec![why]) when ["8: 2kΩ"]
}

seed crate::evaluated as evaluated {
    make evaluated("units-typed", "enable spice\nfn stored(c: F, v: V) -> J {\n    c * v * v / 2\n}\nfn main() {\n    /= stored(1m, 10V)\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 50mJ"]
    break evaluated("units-typed", "enable spice\nfn stored(c: F, v: V) -> J {\n    c * v * v / 2\n}\nfn main() {\n    /= stored(1mH, 10V)\n}\n").unwrap_or_else(|why| vec![why]) when ["6: 50mJ"]
}
