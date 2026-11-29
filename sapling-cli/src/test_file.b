```rust
fn checks_of(block: &Block) -> Vec<String> {
    let mut out = Vec::new();
    for entry in &block.body {
        match entry {
            Entry::Check(c) => out.push(format!("{} {}{}", if c.making { "make" } else { "break" }, c.expr, c.when.as_ref().map(|w| format!(" when {w}")).unwrap_or_default())),
            Entry::Block(inner) => out.push(format!("{} {} {{ {} }}", inner.kind.word(), inner.targets.join(", "), checks_of(inner).join("; "))),
            Entry::Statement(s) => out.push(s.text.clone()),
        }
    }
    out
}

fn read_back(text: &str) -> Result<Vec<String>, String> {
    let read = parse(text, std::path::Path::new("t.b"))?;
    Ok(read
        .blocks
        .iter()
        .map(|block| format!("{} {} as {}: {}", block.kind.word(), block.targets.join(", "), block.aliases.join(", "), checks_of(block).join("; ")))
        .collect())
}
```

seed parse {
    make read_back("seed half as h {\n    make h(7) when 3\n    break h(8) when 3\n}\n") when ["seed half as h: make h(7) when 3; break h(8) when 3"]
    break read_back("seed half as h\n    make h(7) when 3\n}\n") when ["seed half as h: make h(7) when 3; break h(8) when 3"]

    seed parse {
        make read_back("seed f {\n    make f(\" when \", \"}\") when 1\n    break f(\"\") when 1\n}\n") when ["seed f as f: make f(\" when \", \"}\") when 1; break f(\"\") when 1"]
        break read_back("seed f {\n    make f(\" when \") when 1\n    break f(\"\") when 1\n}\n") when ["seed f as f: make f(\" when \", \"}\") when 1; break f(\"\") when 1"]
    }

    seed parse {
        make read_back("seed outer {\n    make outer() when 1\n    break outer() when 2\n\n    seed inner {\n        make inner() when 1\n        break inner() when 2\n    }\n}\n") when ["seed outer as outer: make outer() when 1; break outer() when 2; seed inner { make inner() when 1; break inner() when 2 }"]
        break read_back("seed outer {\n    make outer() when 1\n    break outer() when 2\n}\n\nseed inner {\n    make inner() when 1\n    break inner() when 2\n}\n") when ["seed outer as outer: make outer() when 1; break outer() when 2; seed inner { make inner() when 1; break inner() when 2 }"]
    }

    seed parse {
        make read_back("branch [<Cents as Display>::fmt, shown] as [fmt, s] {\n    make s(1) when 1\n    break fmt(1) when 2\n    break s(2) when 1\n}\n") when ["branch <Cents as Display>::fmt, shown as fmt, s: make s(1) when 1; break fmt(1) when 2; break s(2) when 1"]
        break read_back("branch [<Cents as Display>::fmt, shown] as [fmt] {\n    make s(1) when 1\n    break fmt(1) when 2\n    break s(2) when 1\n}\n") when ["branch <Cents as Display>::fmt, shown as fmt, s: make s(1) when 1; break fmt(1) when 2; break s(2) when 1"]
    }
}
