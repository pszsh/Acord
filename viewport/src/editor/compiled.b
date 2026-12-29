seed placed as placed {
    make placed("A note.\n\nlet x = 4\nThat is four.\n/= x * 3\n").unwrap() when ["→ 12"]
    break placed("A note.\n\nfn main() {\nlet x = 4\nThat is four.\n/= x * 3\n}\n").unwrap() when ["→ 12"]
}

seed placed as placed {
    make placed("A whole number past what an f64 holds.\n\n/= 9007199254740993\n").unwrap() when ["→ 9007199254740993"]
    break placed("enable f64\n\nA whole number past what an f64 holds.\n\n/= 9007199254740993\n").unwrap() when ["→ 9007199254740993"]
}

seed placed as placed {
    make placed("const K = 1.5\n/= K * 2\n").unwrap() when ["→ 3"]
    break placed("const K = 1.5\n/= K * 3\n").unwrap() when ["→ 3"]
}

seed placed as placed {
    make placed("fn main() {\n    let x: i64 = \"four\"\n    /= x\n}\n").unwrap() when ["⚠ mismatched types"]
    break placed("fn main() {\n    let x: i64 = 4\n    /= x\n}\n").unwrap() when ["⚠ mismatched types"]
}

seed placed as placed {
    make placed("fn half(x) {\n    x / 2\n}\n/= half(7)\nlet n: i64 = 7\n/= half(n)\n").unwrap() when ["→ 3.5", "→ 3"]
    break placed("fn half(x) {\n    x / 2\n}\n/= half(7)\nlet n = 7\n/= half(n)\n").unwrap() when ["→ 3.5", "→ 3"]
}

seed placed as placed {
    make placed("# one\n\n/= 1 + 1\n\n# two\n\n/= 2 + 2\n").unwrap() when ["→ 2", "→ 4"]
    break placed("# one\n\n/= 1 + 1\n\n# two\n\nNothing here.\n").unwrap() when ["→ 2", "→ 4"]
}

seed placed as derived {
    make derived("#[derive(Debug)]\nstruct Point {\n    x: i64,\n}\nlet at = Point { x: 3 }\n/= at\n").unwrap() when ["→ Point { x: 3 }"]
    break derived("struct Point {\n    x: i64,\n}\nlet at = Point { x: 3 }\n/= at\n").unwrap() when ["→ Point { x: 3 }"]
}

seed placed as shaped {
    make shaped("shape Row: u8 {\n    { kind: u2 = 1, left: u6 }\n}\nlet row = Row { kind: 1, left: 5 }\n/= u8::from(row)\n").unwrap() when ["→ 21"]
    break shaped("shape Row: u8 {\n    { kind: u2 = 1, left: u6 }\n}\nlet row = Row { kind: 1, left: 6 }\n/= u8::from(row)\n").unwrap() when ["→ 21"]
}

seed placed as placed {
    make placed("let notes = [(\"groceries\", 1), (\"taxes\", 12)]\n\nfor (name, pages) in notes {\n    if pages > 10 {\n        /= name\n    }\n}\n").unwrap() when ["→ taxes"]
    break placed("let notes = [(\"groceries\", 1), (\"taxes\", 12)]\n\nfor (name, pages) in notes {\n    if pages > 0 {\n        /= name\n    }\n}\n").unwrap() when ["→ taxes"]
}

seed placed_in_source as source {
    make source("enable complex\n\nfn across(w, h) {\n    (w * w + h * h).sqrt()\n}\n\nfn main() {\n    /= across(3, 4)\n    /= 7 / 2\n    /= 3;;4\n}\n").unwrap() when ["→ 5", "→ 3.5", "→ 3+4i"]
    break source("enable i64\nenable complex\n\nfn main() {\n    /= 5\n    /= 7 / 2\n    /= 3;;4\n}\n").unwrap() when ["→ 5", "→ 3.5", "→ 3+4i"]
}
