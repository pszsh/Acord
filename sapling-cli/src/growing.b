```rust
fn verdicts_of(name: &str, lib: &str, tests: &str) -> Result<Vec<String>, String> {
    grown_with(name, "", lib, tests)
}

fn verdicts_when_release_aborts(name: &str, lib: &str, tests: &str) -> Result<Vec<String>, String> {
    grown_with(name, "\n[profile.release]\npanic = \"abort\"\n", lib, tests)
}

fn grown_with(name: &str, profile: &str, lib: &str, tests: &str) -> Result<Vec<String>, String> {
    let root = std::env::temp_dir().join(format!("sapling-grown-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).map_err(|e| e.to_string())?;
    std::fs::write(root.join("Cargo.toml"), format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{profile}")).map_err(|e| e.to_string())?;
    std::fs::write(root.join("src/lib.rs"), lib).map_err(|e| e.to_string())?;
    std::fs::write(root.join("src/lib.b"), tests).map_err(|e| e.to_string())?;
    let files = crate::read_rust_files(&[root.display().to_string().as_str()])?;
    let grown = run(&root, &root.join(crate::paths::STAGE), &files, None);
    for made in [staged_at(&root)?, built_at(&root)?, root.clone()] {
        let _ = std::fs::remove_dir_all(made);
    }
    Ok(grown?.map(|g| g.entries.into_iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect()).unwrap_or_default())
}

fn halves() -> String {
    "fn half(n: i64) -> i64 { n / 2 }\n".to_string()
}

fn wide_by(shift: u32) -> String {
    format!("pub fn wide() -> i64 {{ (1 << {shift}) + 1 }}\n")
}

fn odd_panics() -> String {
    "pub fn halved(x: i64) -> i64 {\n    if x % 2 != 0 {\n        panic!(\"{x} is odd\");\n    }\n    x / 2\n}\n".to_string()
}

fn halved_tests(odd: i64) -> String {
    format!("seed halved {{\n    make halved({odd}) when Err(\"3 is odd\")\n    break halved(4) when Err(\"3 is odd\")\n}}\n")
}

fn largest_of() -> String {
    "pub fn largest<T: PartialOrd + Copy>(xs: &[T]) -> T {\n    let mut most = xs[0];\n    for &x in xs {\n        if x > most {\n            most = x;\n        }\n    }\n    most\n}\n".to_string()
}

fn most_tests(target: &str) -> String {
    format!("seed {target} as most {{\n    make most([3, 9, 4]) when 9\n    break most([3, 4]) when 9\n}}\n")
}

fn tallies() -> String {
    "#[derive(Clone)]\npub struct Tally(i64);\n\nimpl Tally {\n    pub fn new() -> Tally {\n        Tally(0)\n    }\n\n    pub fn add(self, n: i64) -> Tally {\n        Tally(self.0 + n)\n    }\n\n    pub fn total(&self) -> i64 {\n        self.0\n    }\n}\n".to_string()
}

fn tally_tests(wanted: &str) -> String {
    format!("seed Tally::total as total {{\n    make total(add(add(Tally::new(), 4), 5)) when {wanted}\n    break total(add(Tally::new(), 4)) when {wanted}\n\n    seed Tally::add as add {{\n        make total(add(Tally::new(), 2)) when 2\n        break total(Tally::new()) when 2\n    }}\n}}\n")
}

fn counts() -> String {
    "pub fn counted(n: i64) -> Vec<i64> { (0..n).collect() }\n".to_string()
}

fn count_tests(wanted: &str) -> String {
    format!("seed counted {{\n    make counted(3) when {wanted}\n    break counted(2) when {wanted}\n}}\n")
}

fn wide_list_by(shift: u32) -> String {
    format!("pub fn wide_list() -> Vec<i64> {{ vec![(1 << {shift}) + 1] }}\n")
}

fn wide_list_tests() -> String {
    "seed wide_list {\n    make wide_list() when Err(\"1152921504606846977 is past the whole numbers a number holds exactly\")\n    break wide_list() when [1]\n}\n".to_string()
}

fn totals() -> String {
    "pub fn total(xs: &[f64]) -> f64 { xs.iter().sum() }\n".to_string()
}

fn total_tests(wanted: &str) -> String {
    format!("seed total {{\n    make total([1.5, 2.5]) when {wanted}\n    break total([1.5]) when {wanted}\n}}\n")
}

fn greets() -> String {
    "pub fn greet(name: &str) -> String { format!(\"hi {name}\") }\n".to_string()
}

fn greet_tests(wanted: &str) -> String {
    format!("seed greet {{\n    make greet(\"jess\") when \"{wanted}\"\n    break greet(\"sam\") when \"{wanted}\"\n}}\n")
}

fn wide_tests() -> String {
    "seed wide {\n    make wide() when Err(\"1152921504606846977 is past the whole numbers a number holds exactly\")\n    break wide() when 1\n}\n".to_string()
}
```

seed run {
    make verdicts_of("halves", halves(), "seed half {\n    make half(7) when 3\n    break half(8) when 3\n}\n") when ["half passed"]
    break verdicts_of("halves_wrongly", halves(), "seed half {\n    make half(7) when 4\n    break half(8) when 3\n}\n") when ["half passed"]

    seed run {
        make verdicts_of("past", wide_by(60), wide_tests()) when ["wide passed"]
        break verdicts_of("within", wide_by(52), wide_tests()) when ["wide passed"]
    }

    seed run {
        make verdicts_when_release_aborts("aborting", odd_panics(), halved_tests(3)) when ["halved passed"]
        break verdicts_when_release_aborts("aborting_even", odd_panics(), halved_tests(6)) when ["halved passed"]
    }

    seed run {
        make verdicts_of("tallies", tallies(), tally_tests("9")) when ["Tally::total passed", "Tally::add passed"]
        break verdicts_of("tallies_wrongly", tallies(), tally_tests("8")) when ["Tally::total passed", "Tally::add passed"]
    }

    seed run {
        make verdicts_of("counts", counts(), count_tests("[0, 1, 2]")) when ["counted passed"]
        break verdicts_of("counts_wrongly", counts(), count_tests("[0, 1]")) when ["counted passed"]
    }

    seed run {
        make verdicts_of("wide_list", wide_list_by(60), wide_list_tests()) when ["wide_list passed"]
        break verdicts_of("narrow_list", wide_list_by(52), wide_list_tests()) when ["wide_list passed"]
    }

    seed run {
        make verdicts_of("totals", totals(), total_tests("4")) when ["total passed"]
        break verdicts_of("totals_wrongly", totals(), total_tests("3")) when ["total passed"]
    }

    seed run {
        make verdicts_of("greets", greets(), greet_tests("hi jess")) when ["greet passed"]
        break verdicts_of("greets_wrongly", greets(), greet_tests("hi sam")) when ["greet passed"]
    }

    seed run {
        make verdicts_of("generic", largest_of(), most_tests("largest::<i64>")) when ["largest::<i64> passed"]
        break verdicts_of("generic_unnamed", largest_of(), most_tests("largest")) when ["largest::<i64> passed"]
    }
}
