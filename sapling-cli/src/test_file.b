seed parse {
    make parse("seed half as h {\n    make h(7) when 3\n    break h(8) when 3\n}\n", "t.b").blocks[0].aliases when ["h"]
    break parse("seed half as h\n    make h(7) when 3\n    break h(8) when 3\n}\n", "t.b").blocks[0].aliases when ["h"]
}

seed parse {
    make parse("seed f {\n    make f(1) when 1\n    break f(1) when 2\n}\n", "t.b") when Err("t.b:3: this breaking case runs `f(1)`, exactly what the claim on line 2 runs [Code#`E::Same_Case`] - See: sapling help -e E::Same_Case for more info.")
    break parse("seed f {\n    make f(1) when 1\n    let n = 2\n    break f(1) when 2\n}\n", "t.b") when Err("t.b:3: this breaking case runs `f(1)`, exactly what the claim on line 2 runs [Code#`E::Same_Case`] - See: sapling help -e E::Same_Case for more info.")
}

seed parse {
    make parse("seed f {\n    make g(1) when 1\n    break f(2) when 1\n}\n", "t.b") when Err("t.b:2: this claim never calls `f` [Code#`E::Seed_Not_Called`] - See: sapling help -e E::Seed_Not_Called for more info.")
    break parse("seed f {\n    make f(1) when 1\n    break f(2) when 1\n}\n", "t.b") when Err("t.b:2: this claim never calls `f` [Code#`E::Seed_Not_Called`] - See: sapling help -e E::Seed_Not_Called for more info.")

    seed parse {
        make parse("branch [f, g] as [a, b] {\n    make a(1) when 1\n    break a(2) when 1\n    break h(2) when 1\n}\n", "t.b") when Err("t.b:4: this breaking case never calls `a` or `b` [Code#`E::Seed_Not_Called`] - See: sapling help -e E::Seed_Not_Called for more info.")
        break parse("branch [f, g] as [a, b] {\n    make a(1) when 1\n    break a(2) when 1\n    break b(2) when 1\n}\n", "t.b") when Err("t.b:4: this breaking case never calls `a` or `b` [Code#`E::Seed_Not_Called`] - See: sapling help -e E::Seed_Not_Called for more info.")
    }

    seed parse {
        make parse("seed f {\n    make g(\"x.f(1)\") when 1\n    break f(2) when 1\n}\n", "t.b") when Err("t.b:2: this claim never calls `f` [Code#`E::Seed_Not_Called`] - See: sapling help -e E::Seed_Not_Called for more info.")
        break parse("seed f {\n    make g(x).f(1) when 1\n    break f(2) when 1\n}\n", "t.b") when Err("t.b:2: this claim never calls `f` [Code#`E::Seed_Not_Called`] - See: sapling help -e E::Seed_Not_Called for more info.")
    }
}

seed parse {
    make parse("fn f(x) { x }\n", "t.b") when Err("t.b:1: a test file defines nothing, and this line opens `fn` [Code#`E::Defined_Here`] - See: sapling help -e E::Defined_Here for more info.")
    break parse("let f = 1\n", "t.b") when Err("t.b:1: a test file defines nothing, and this line opens `fn` [Code#`E::Defined_Here`] - See: sapling help -e E::Defined_Here for more info.")

    seed parse {
        make parse("```rust\nfn f() {}\n```\n", "t.b") when Err("t.b:1: a test file holds no code block; a check calls the program itself [Code#`E::Defined_Here`] - See: sapling help -e E::Defined_Here for more info.")
        break parse("let rust = 1\n", "t.b") when Err("t.b:1: a test file holds no code block; a check calls the program itself [Code#`E::Defined_Here`] - See: sapling help -e E::Defined_Here for more info.")
    }

    seed parse {
        make parse("pub(crate) const fn f() {}\n", "t.b") when Err("t.b:1: a test file defines nothing, and this line opens `fn` [Code#`E::Defined_Here`] - See: sapling help -e E::Defined_Here for more info.")
        break parse("const f = 1\n", "t.b") when Err("t.b:1: a test file defines nothing, and this line opens `fn` [Code#`E::Defined_Here`] - See: sapling help -e E::Defined_Here for more info.")
    }

    seed parse {
        make parse("struct Point { x: f64 }\n", "t.b") when Err("t.b:1: a test file defines nothing, and this line opens `struct` [Code#`E::Defined_Here`] - See: sapling help -e E::Defined_Here for more info.")
        break parse("let structure = 1\n", "t.b") when Err("t.b:1: a test file defines nothing, and this line opens `struct` [Code#`E::Defined_Here`] - See: sapling help -e E::Defined_Here for more info.")
    }
}
