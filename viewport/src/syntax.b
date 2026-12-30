seed words_drawn_as_types as types {
    make types("fn scaled(a: i64, b) -> Vec<a64> {") when ["i64", "Vec", "a64"]
    break types("fn scaled(a, b) -> scaled_all {") when ["i64", "Vec", "a64"]

    make types("let n = 7u32 + x as u8") when ["u8"]
    break types("let n = 7 + u32 + x as u8") when ["u8"]
}

seed line_fonts as fonts {
    make fonts("Prose.\n```rust\nlet a = 1; run(a)\n```\nMore prose.\n", 2) when ["Unsigned", "pll", "pll", "pll", "Unsigned"]
    break fonts("Prose.\n```rust\nlet a = 1; run(a)\n\nMore prose.\n", 2) when ["Unsigned", "pll", "pll", "pll", "Unsigned"]

    make fonts("Prose.\n```rust\nuse a::{\n    b,\n};\n```\nMore prose.\n", 0) when ["Unsigned", "pll", "pll", "pll", "pll", "pll", "Unsigned"]
    break fonts("Prose.\nuse a::{\n    b,\n};\n```\nMore prose.\n", 0) when ["Unsigned", "pll", "pll", "pll", "pll", "pll", "Unsigned"]

    make fonts("Prose.\n```rust\nlet a = 1; run(a)\n```\nMore prose.\n", 4) when ["Unsigned", "pll", "pll", "pll", "Unsigned"]
    break fonts("Prose.\n```rust\nlet a = 1; run(a)\n```\nMore `prose`.\n", 4) when ["Unsigned", "pll", "pll", "pll", "Unsigned"]
}

seed words_drawn as words {
    make words("enable complex", 0) when ["enable keyword", "complex type"]
    break words("enable lights", 0) when ["enable keyword", "complex type"]

    make words("pub shape Word: u32 {", 0) when ["pub keyword", "shape definition", "Word type", "u32 type"]
    break words("let shape = 4", 0) when ["pub keyword", "shape definition", "Word type", "u32 type"]

    make words("    { kind: u2 = 0, level: i24 }", 0) when ["kind plain", "u2 type", "0 number", "level plain", "i24 type"]
    break words("    { kind: u0 = 0, level: i129 }", 0) when ["kind plain", "u2 type", "0 number", "level plain", "i24 type"]

    make words("hole along(13) by |value| value", 0) when ["hole keyword", "along function", "13 number", "by keyword", "value plain", "value plain"]
    break words("hole(13) + by | value | value", 0) when ["hole keyword", "along function", "13 number", "by keyword", "value plain", "value plain"]

    make words("match word {", 0) when ["match keyword", "word plain"]
    break words("matched word {", 0) when ["match keyword", "word plain"]

    make words("i32::from(level).log2()", 0) when ["i32 type", "from function", "level plain", "log2 function"]
    break words("i32::from.level.log2", 0) when ["i32 type", "from function", "level plain", "log2 function"]

    make words("470e-12 + 0xe0191u32 + 2.5.round()", 0) when ["470e-12 number", "0xe0191u32 number", "2.5 number", "round function"]
    break words("470e - 12 + 0xe0191u32 + 2.5.round()", 0) when ["470e-12 number", "0xe0191u32 number", "2.5 number", "round function"]

    make words("resonance(2.5H, 470pF) + 10m meters / 4.7kΩ", 0) when ["resonance name", "2.5 number", "H type", "470 number", "pF type", "10 number", "m type", "meters type", "4.7 number", "kΩ type"]
    break words("resonance(2.5, 470) + 10 * meters / 4.7", 0) when ["resonance name", "2.5 number", "H type", "470 number", "pF type", "10 number", "m type", "meters type", "4.7 number", "kΩ type"]

    make words("for i in 0..5 if 3 xor 4 as u8", 0) when ["for keyword", "i name", "in keyword", "0 number", "5 number", "if keyword", "3 number", "xor keyword", "4 number", "as keyword", "u8 type"]
    break words("for i in 0..5 volts", 0) when ["for keyword", "i name", "in keyword", "0 number", "5 number", "if keyword", "3 number", "xor keyword", "4 number", "as keyword", "u8 type"]

    seed words_drawn as tests {
        make tests("seed rung as r {\n    make r(2) when 4\n}", 0) when ["seed definition", "rung name", "as keyword", "r name"]
        break tests("let seed = rung\n", 0) when ["seed definition", "rung name", "as keyword", "r name"]

        make tests("seed rung as r {\n    make r(2) when 4\n}", 1) when ["make keyword", "r name", "2 number", "when keyword", "4 number"]
        break tests("seed rung as r {\n    maker(2) + when\n}", 1) when ["make keyword", "r name", "2 number", "when keyword", "4 number"]
    }
}
