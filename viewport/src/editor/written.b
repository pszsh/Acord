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
