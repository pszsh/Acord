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
