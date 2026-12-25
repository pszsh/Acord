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
