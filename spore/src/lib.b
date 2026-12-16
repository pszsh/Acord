seed compiled as edited {
    make edited("spore/plots/buffered/Cargo.toml", "src/lib.rs", "pub fn answer() -> i32 {\n    2\n}\n") when true
    break edited("spore/plots/buffered/Cargo.toml", "src/lib.rs", "pub fn answer() -> i32 {\n    \"two\"\n}\n") when true
}

seed told {
    make told("spore/plots/buffered/Cargo.toml", "src/lib.rs", "pub fn answer() -> i32 {\n    \"two\"\n}\n") when "error[E0308]: mismatched types"
    break told("spore/plots/buffered/Cargo.toml", "src/lib.rs", "pub fn answer() -> i32 {\n    2\n}\n") when "error[E0308]: mismatched types"
}

seed edited_after_disk_write as held {
    make held("spore/plots/parts", "src/lib.rs", "mod part;\n\npub fn answer() -> i32 {\n    part::one() + 1\n}\n", "src/part.rs", "pub fn one() -> i32 {\n    \"one\"\n}\n") when true
    break held("spore/plots/parts", "src/lib.rs", "mod part;\nmod extra;\n\npub fn answer() -> i32 {\n    part::one() + 1\n}\n", "src/extra.rs", "pub fn two() -> i32 {\n    \"two\"\n}\n") when true
}

seed patched as placed {
    make placed("spore/plots/placed", "answer", "answer", "fn tens(x: i32) -> i32 {\n    x * 10\n}\n\nfn inner(x: i32) -> i32 {\n    x + 1\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i32 {\n    tens(2)\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn guarded() -> i32 {\n    std::panic::catch_unwind(|| inner(1)).unwrap_or(-1)\n}\n") when 20
    break placed("spore/plots/placed", "answer", "answer", "fn tens(x: i32) -> i32 {\n    x * 10\n}\n\nfn inner(x: i32) -> i32 {\n    x + 1\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i32 {\n    tens(1)\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn guarded() -> i32 {\n    std::panic::catch_unwind(|| inner(1)).unwrap_or(-1)\n}\n") when 20

    seed patched as unwound {
        make unwound("spore/plots/placed", "inner", "guarded", "fn tens(x: i32) -> i32 {\n    x * 10\n}\n\nfn inner(x: i32) -> i32 {\n    if x > 0 {\n        panic!(\"spore's placed code panics\")\n    }\n    x + 1\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i32 {\n    tens(1)\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn guarded() -> i32 {\n    std::panic::catch_unwind(|| inner(1)).unwrap_or(-1)\n}\n") when -1
        break unwound("spore/plots/placed", "inner", "guarded", "fn tens(x: i32) -> i32 {\n    x * 10\n}\n\nfn inner(x: i32) -> i32 {\n    if x > 5 {\n        panic!(\"spore's placed code panics\")\n    }\n    x + 1\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i32 {\n    tens(1)\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn guarded() -> i32 {\n    std::panic::catch_unwind(|| inner(1)).unwrap_or(-1)\n}\n") when -1
    }
}

seed jitted as reloaded {
    make reloaded("spore_seed_jit_patch", "#[unsafe(no_mangle)]\npub extern \"C\" fn f() -> i32 {\n    1\n}\n", "#[unsafe(no_mangle)]\npub extern \"C\" fn f() -> i32 {\n    2\n}\n", "f", "f") when 20
    break reloaded("spore_seed_jit_unchanged", "#[unsafe(no_mangle)]\npub extern \"C\" fn f() -> i32 {\n    1\n}\n", "#[unsafe(no_mangle)]\npub extern \"C\" fn f() -> i32 {\n    1\n}\n", "f", "f") when 20

    seed jitted as rebuilt {
        make rebuilt("spore_seed_jit_added", "#[unsafe(no_mangle)]\npub extern \"C\" fn f() -> i32 {\n    1\n}\n", "#[unsafe(no_mangle)]\npub extern \"C\" fn f() -> i32 {\n    1\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn g() -> i32 {\n    7\n}\n", "g", "g") when 71
        break rebuilt("spore_seed_jit_body", "#[unsafe(no_mangle)]\npub extern \"C\" fn f() -> i32 {\n    1\n}\n", "#[unsafe(no_mangle)]\npub extern \"C\" fn f() -> i32 {\n    7\n}\n", "f", "f") when 71
    }
}

seed patched as carried {
    make carried("spore/plots/closure", "answer", "answer", "mod apply {\n    #[inline(never)]\n    pub fn twice<F: Fn(i32) -> i32>(f: F) -> i32 {\n        f(f(1))\n    }\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i32 {\n    apply::twice(|x| x * 5)\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn unrelated() -> i32 {\n    0\n}\n") when 25
    break carried("spore/plots/closure", "unrelated", "answer", "mod apply {\n    #[inline(never)]\n    pub fn twice<F: Fn(i32) -> i32>(f: F) -> i32 {\n        f(f(1))\n    }\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i32 {\n    apply::twice(|x| x * 5)\n}\n\n#[unsafe(no_mangle)]\npub extern \"C\" fn unrelated() -> i32 {\n    0\n}\n") when 25
}

seed patched_running as agent {
    make agent("spore/plots/running", "a::answer", "mod a {\n    #[inline(never)]\n    pub fn answer() -> i32 {\n        tens(2)\n    }\n\n    fn tens(x: i32) -> i32 {\n        x * 10\n    }\n}\n\nmod b {\n    #[inline(never)]\n    pub fn unrelated() -> i32 {\n        0\n    }\n}\n\nfn main() {\n    let mut line = String::new();\n    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {\n        println!(\"{} {}\", a::answer(), b::unrelated());\n        line.clear();\n    }\n}\n") when "10 0 then 20 0"
    break agent("spore/plots/running", "b::unrelated", "mod a {\n    #[inline(never)]\n    pub fn answer() -> i32 {\n        tens(2)\n    }\n\n    fn tens(x: i32) -> i32 {\n        x * 10\n    }\n}\n\nmod b {\n    #[inline(never)]\n    pub fn unrelated() -> i32 {\n        0\n    }\n}\n\nfn main() {\n    let mut line = String::new();\n    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {\n        println!(\"{} {}\", a::answer(), b::unrelated());\n        line.clear();\n    }\n}\n") when "10 0 then 20 0"
}

seed edited as moved {
    make moved("spore/plots/lines", "below", "#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i32 {\n    let x = 1;\n    x\n}\n\nmod down {\n    #[unsafe(no_mangle)]\n    pub extern \"C\" fn below() -> i32 {\n        line!() as i32\n    }\n}\n") when 10
    break moved("spore/plots/lines", "below", "#[unsafe(no_mangle)]\npub extern \"C\" fn answer() -> i32 {\n    let x = 1; x\n}\n\nmod down {\n    #[unsafe(no_mangle)]\n    pub extern \"C\" fn below() -> i32 {\n        line!() as i32\n    }\n}\n") when 10
}

seed handed {
    make handed("fn main() {}", true) when "/spore/handed.rs fn main() {}"
    break handed("fn main() {}", false) when "/spore/handed.rs fn main() {}"
}

seed lived as patched {
    make patched("spore/plots/live", "mod a {\n    #[inline(never)]\n    pub fn answer() -> i32 {\n        tens(2)\n    }\n\n    fn tens(x: i32) -> i32 {\n        x * 10\n    }\n}\n\nmod b {\n    #[inline(never)]\n    pub fn unrelated() -> i32 {\n        0\n    }\n}\n\nfn main() {\n    let mut line = String::new();\n    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {\n        println!(\"{} {}\", a::answer(), b::unrelated());\n        line.clear();\n    }\n}\n") when "10 0 then 20 0, patched"
    break patched("spore/plots/live", "const TWO: i32 = 2;\n\nmod a {\n    #[inline(never)]\n    pub fn answer() -> i32 {\n        tens(super::TWO)\n    }\n\n    fn tens(x: i32) -> i32 {\n        x * 10\n    }\n}\n\nmod b {\n    #[inline(never)]\n    pub fn unrelated() -> i32 {\n        0\n    }\n}\n\nfn main() {\n    let mut line = String::new();\n    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {\n        println!(\"{} {}\", a::answer(), b::unrelated());\n        line.clear();\n    }\n}\n") when "10 0 then 20 0, patched"
}

seed lived as restarted {
    make restarted("spore/plots/live", "const TWO: i32 = 2;\n\nmod a {\n    #[inline(never)]\n    pub fn answer() -> i32 {\n        tens(super::TWO)\n    }\n\n    fn tens(x: i32) -> i32 {\n        x * 10\n    }\n}\n\nmod b {\n    #[inline(never)]\n    pub fn unrelated() -> i32 {\n        0\n    }\n}\n\nfn main() {\n    let mut line = String::new();\n    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {\n        println!(\"{} {}\", a::answer(), b::unrelated());\n        line.clear();\n    }\n}\n") when "10 0 then 20 0, restarted"
    break restarted("spore/plots/live", "mod a {\n    #[inline(never)]\n    pub fn answer() -> i32 {\n        tens(2)\n    }\n\n    fn tens(x: i32) -> i32 {\n        x * 10\n    }\n}\n\nmod b {\n    #[inline(never)]\n    pub fn unrelated() -> i32 {\n        0\n    }\n}\n\nfn main() {\n    let mut line = String::new();\n    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {\n        println!(\"{} {}\", a::answer(), b::unrelated());\n        line.clear();\n    }\n}\n") when "10 0 then 20 0, restarted"
}

seed lived as refused {
    make refused("spore/plots/live", "mod a {\n    #[inline(never)]\n    pub fn answer() -> i32 {\n        tens(2\n    }\n\n    fn tens(x: i32) -> i32 {\n        x * 10\n    }\n}\n\nmod b {\n    #[inline(never)]\n    pub fn unrelated() -> i32 {\n        0\n    }\n}\n\nfn main() {\n    let mut line = String::new();\n    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {\n        println!(\"{} {}\", a::answer(), b::unrelated());\n        line.clear();\n    }\n}\n") when "10 0 then 10 0, refused"
    break refused("spore/plots/live", "mod a {\n    #[inline(never)]\n    pub fn answer() -> i32 {\n        tens(2)\n    }\n\n    fn tens(x: i32) -> i32 {\n        x * 10\n    }\n}\n\nmod b {\n    #[inline(never)]\n    pub fn unrelated() -> i32 {\n        0\n    }\n}\n\nfn main() {\n    let mut line = String::new();\n    while std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {\n        println!(\"{} {}\", a::answer(), b::unrelated());\n        line.clear();\n    }\n}\n") when "10 0 then 10 0, refused"
}
