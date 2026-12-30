let note = "# Halves\n\nSome text about halves.\n\nenable f64\n\nfn half(x) {\n    x / 2\n}\n"

seed program_of as program {
    make program(note) when "\n\n\n\nenable f64\n\nfn half(x) {\n    x / 2\n}\n"
    break program("enable f64\n\nfn half(x) {\n    x / 2\n}\n") when "\n\n\n\nenable f64\n\nfn half(x) {\n    x / 2\n}\n"
}

seed crate_files as files {
    make files("halves", "enable f64\n", "")[1].1.lines().nth(1).unwrap_or_default().to_string() when "rustflags = [\"-Zcordial-baseline=f64\"]"
    break files("halves", "enable complex\n", "")[1].1.lines().nth(1).unwrap_or_default().to_string() when "rustflags = [\"-Zcordial-baseline=f64\"]"

    make files("halves", "", "").iter().map(|(path, _)| path.clone()).collect::<Vec<_>>() when ["Cargo.toml", ".cargo/config.toml", "src/halves.a", "src/halves.b"]
    break files("note", "", "").iter().map(|(path, _)| path.clone()).collect::<Vec<_>>() when ["Cargo.toml", ".cargo/config.toml", "src/halves.a", "src/halves.b"]
}
