seed written_lines as found {
    make found("A note.\nfn main() {\nlet x = 4\nThat is four.\n/= x\n}") when [1usize, 5]
    break found("A note.\nfn main() {\nlet x = 4\nif x > 1 {\n/= x\n}") when [1usize, 5]

    seed rewrapped as wrapped {
        make wrapped("fn main() {\nlet x = 4\n}\n/= x\n", true) when "fn main() {\nlet x = 4\n/= x\n}\n"
        break wrapped("fn main() {\nlet x = 4\n}\n/= x\n", false) when "fn main() {\nlet x = 4\n/= x\n}\n"

        make wrapped("fn main() {\nlet x = 4\nThat is four.\n/= x\n}\n", true) when "fn main() {\nlet x = 4\nThat is four.\n/= x\n}\n"
        break wrapped("fn main() {\n\nlet x = 4\nThat is four.\n/= x\n}\n", true) when "fn main() {\n\nlet x = 4\nThat is four.\n/= x\n}\n"

        make wrapped("fn main() {\nJust prose now.\n}\n", true) when "Just prose now.\n"
        break wrapped("fn main() {\nlet x = 1\n}\n", true) when "let x = 1\n"
    }

    seed compiled_code as code {
        make code("fn main() {\nlet x = 4\nThat is four.\n/= x\n}", true) when "fn main() {\nlet x = 4\n\n/= x\n}"
        break code("fn main() {\nlet x = 4\nThat is four.\n/= x\n}", false) when "fn main() {\nlet x = 4\n\n/= x\n}"
    }
}

seed rewrapped as wrapped {
    make wrapped("A note.\n\nlet x = 4\n/= x * 3\n", false) when "A note.\n\nfn main() {\nlet x = 4\n/= x * 3\n}\n"
    break wrapped("A note.\n\nfn three(x) { x * 3 }\n/= three(4)\n", false) when "A note.\n\nfn main() {\nfn three(x) { x * 3 }\n/= three(4)\n}\n"

    make wrapped("let x = 4\nif x > 1 {\n/= x\n}\nThe end.\n", false) when "fn main() {\nlet x = 4\nif x > 1 {\n/= x\n}\n}\nThe end.\n"
    break wrapped("let x = 4\nif x > 1 {\n/= x\nThe end.\n", false) when "fn main() {\nlet x = 4\nif x > 1 {\n/= x\n}\n}\nThe end.\n"
}

let whole = "fn coil(r) {\n    let hz = 1000\n    let twice = r * hz\n    twice\n}\n\nfn main() {\n/= coil(2)\n}\n"

seed rewrapped as untouched {
    make untouched(&whole.replace("1000", "if r > 0 { 1000 }}"), true) when whole.replace("1000", "if r > 0 { 1000 }}")
    break untouched(&whole.replace("let twice", "}\n    let twice").replace("twice\n}", "twice"), true) when whole.replace("let twice", "}\n    let twice").replace("twice\n}", "twice")

    make untouched(&whole.replace("1000", "if r > 0 { 1000"), true) when whole.replace("1000", "if r > 0 { 1000")
    break untouched(&whole.replace("/= coil(2)\n}\n", "}\n/= coil(2)\n"), true) when whole.replace("/= coil(2)\n}\n", "}\n/= coil(2)\n")
}

let quoted = "# Math\n\n```cordial\nlet m = 100\n/= m * 2\n```\n\n## Next\n\n```rust\nfn L(f, c) {\n    f * c\n}\n```\n"

seed rewrapped as quoted_code {
    make quoted_code(quoted, false) when quoted
    break quoted_code(&quoted.replace("```cordial\n", ""), false) when quoted.replace("```cordial\n", "")

    make quoted_code(&format!("{quoted}\n/= 2\n"), false) when format!("{quoted}\nfn main() {{\n/= 2\n}}\n")
    break quoted_code(&format!("{quoted}```\n\n/= 2\n"), false) when format!("{quoted}```\n\nfn main() {{\n/= 2\n}}\n")
}

seed mains_shown as shown {
    make shown("A note.\n\nlet x = 4\n/= x * 3\n", 0) when ["fn main() { [50]", "} [50]"]
    break shown("A note.\n\nlet x = 4\n/= x * 3\n", 2) when ["fn main() { [50]", "} [50]"]

    make shown("A note.\n\nlet x = 4\n/= x * 3\n", 5) when ["fn main() { [100]", "} [100]"]
    break shown("A note.\n\nlet x = 4\n/= x * 3\n", 4) when ["fn main() { [100]", "} [100]"]

    make shown("# one\n\n/= 1 + 1\n\n# two\n\n/= 2 + 2\n", 2) when ["fn main() { [100]", "} [100]", "fn main() { [50]", "} [50]"]
    break shown("# one\n\n/= 1 + 1\n\n# two\n\n/= 2 + 2\n", 8) when ["fn main() { [100]", "} [100]", "fn main() { [50]", "} [50]"]
}
