seed run {
    let files = crate::read_rust_files(&["plots/grown-halves"]).unwrap()
    make run(Path::new("plots/grown-halves"), Path::new("/tmp/sapling-grown/halves"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["half passed"]
    let files = crate::read_rust_files(&["plots/grown-halves-wrongly"]).unwrap()
    break run(Path::new("plots/grown-halves-wrongly"), Path::new("/tmp/sapling-grown/halves-wrongly"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["half passed"]

    seed run {
        let files = crate::read_rust_files(&["plots/refused-defining"]).unwrap()
        make run(Path::new("plots/refused-defining"), Path::new("/tmp/sapling-grown/refused-defining"), &files, None).unwrap().unwrap().report.lines().find(|line| line.starts_with("error")).unwrap_or("").to_string() when "error: a test file defines nothing, and this line opens `fn`"
        let files = crate::read_rust_files(&["plots/grown-halves"]).unwrap()
        break run(Path::new("plots/grown-halves"), Path::new("/tmp/sapling-grown/halves-refused-defining"), &files, None).unwrap().unwrap().report.lines().find(|line| line.starts_with("error")).unwrap_or("").to_string() when "error: a test file defines nothing, and this line opens `fn`"
    }

    seed run {
        let files = crate::read_rust_files(&["plots/refused-same"]).unwrap()
        make run(Path::new("plots/refused-same"), Path::new("/tmp/sapling-grown/refused-same"), &files, None).unwrap().unwrap().report.lines().find(|line| line.starts_with("error")).unwrap_or("").to_string() when "error: this breaking case runs `half(7)`, exactly what the claim on line 2 runs"
        let files = crate::read_rust_files(&["plots/grown-halves"]).unwrap()
        break run(Path::new("plots/grown-halves"), Path::new("/tmp/sapling-grown/halves-refused-same"), &files, None).unwrap().unwrap().report.lines().find(|line| line.starts_with("error")).unwrap_or("").to_string() when "error: this breaking case runs `half(7)`, exactly what the claim on line 2 runs"
    }

    seed run {
        let files = crate::read_rust_files(&["plots/refused-uncalled"]).unwrap()
        make run(Path::new("plots/refused-uncalled"), Path::new("/tmp/sapling-grown/refused-uncalled"), &files, None).unwrap().unwrap().report.lines().find(|line| line.starts_with("error")).unwrap_or("").to_string() when "error: this claim never calls `half`"
        let files = crate::read_rust_files(&["plots/grown-halves"]).unwrap()
        break run(Path::new("plots/grown-halves"), Path::new("/tmp/sapling-grown/halves-refused-uncalled"), &files, None).unwrap().unwrap().report.lines().find(|line| line.starts_with("error")).unwrap_or("").to_string() when "error: this claim never calls `half`"
    }

    seed run {
        let files = crate::read_rust_files(&["plots/refused-unbroken"]).unwrap()
        make run(Path::new("plots/refused-unbroken"), Path::new("/tmp/sapling-grown/refused-unbroken"), &files, None).unwrap().unwrap().report.lines().find(|line| line.starts_with("error")).unwrap_or("").to_string() when "error: this `branch` has no breaking case that calls `t`"
        let files = crate::read_rust_files(&["plots/grown-halves"]).unwrap()
        break run(Path::new("plots/grown-halves"), Path::new("/tmp/sapling-grown/halves-refused-unbroken"), &files, None).unwrap().unwrap().report.lines().find(|line| line.starts_with("error")).unwrap_or("").to_string() when "error: this `branch` has no breaking case that calls `t`"
    }

    seed run {
        let files = crate::read_rust_files(&["plots/grown-tallies"]).unwrap()
        make run(Path::new("plots/grown-tallies"), Path::new("/tmp/sapling-grown/tallies"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["Tally::total passed", "Tally::add passed"]
        let files = crate::read_rust_files(&["plots/grown-tallies-wrongly"]).unwrap()
        break run(Path::new("plots/grown-tallies-wrongly"), Path::new("/tmp/sapling-grown/tallies-wrongly"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["Tally::total passed", "Tally::add passed"]

        seed run {
            let files = crate::read_rust_files(&["plots/grown-tallies-wrongly"]).unwrap()
            make run(Path::new("plots/grown-tallies-wrongly"), Path::new("/tmp/sapling-grown/tallies-wrongly"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["Tally::total failed", "Tally::add not run"]
            let files = crate::read_rust_files(&["plots/grown-tallies"]).unwrap()
            break run(Path::new("plots/grown-tallies"), Path::new("/tmp/sapling-grown/tallies"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["Tally::total failed", "Tally::add not run"]
        }
    }

    seed run {
        let files = crate::read_rust_files(&["plots/grown-binary"]).unwrap()
        make run(Path::new("plots/grown-binary"), Path::new("/tmp/sapling-grown/binary"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["twice passed"]
        let files = crate::read_rust_files(&["plots/grown-binary-wrongly"]).unwrap()
        break run(Path::new("plots/grown-binary-wrongly"), Path::new("/tmp/sapling-grown/binary-wrongly"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["twice passed"]
    }

    seed run {
        let files = crate::read_rust_files(&["plots/grown-crates"]).unwrap()
        make run(Path::new("plots/grown-crates"), Path::new("/tmp/sapling-grown/crates"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["reach_of passed", "span passed", "level passed"]
        let files = crate::read_rust_files(&["plots/grown-crates-wrongly"]).unwrap()
        break run(Path::new("plots/grown-crates-wrongly"), Path::new("/tmp/sapling-grown/crates-wrongly"), &files, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["reach_of passed", "span passed", "level passed"]

        seed run {
            let good = crate::read_rust_files(&["plots/grown-crates"]).unwrap()
            let wrong = crate::read_rust_files(&["plots/grown-crates-wrongly"]).unwrap()
            let built_first = run(Path::new("plots/grown-crates"), Path::new("/tmp/sapling-grown/crates"), &good, None).unwrap()
            make run(Path::new("plots/grown-crates-wrongly"), Path::new("/tmp/sapling-grown/crates-wrongly"), &wrong, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["reach_of failed", "span failed", "level failed"]
            let built_first = run(Path::new("plots/grown-crates-wrongly"), Path::new("/tmp/sapling-grown/crates-wrongly"), &wrong, None).unwrap()
            break run(Path::new("plots/grown-crates"), Path::new("/tmp/sapling-grown/crates"), &good, None).unwrap().unwrap().entries.iter().map(|e| format!("{} {}", e.seed, e.verdict)).collect::<Vec<_>>() when ["reach_of failed", "span failed", "level failed"]
        }
    }
}

seed run {
    let files = crate::read_rust_files(&["plots/grown-halves"]).unwrap()
    make run(Path::new("plots/grown-halves"), Path::new("/tmp/sapling-grown/halves-told"), &files, None).unwrap().unwrap().report when "seed    src/lib.b:1 half passed\n        broke: src/lib.b:3: got 4, wanted 3\nresult: ok. 1 passed; 0 failed; 0 rejected; 0 not run\nscore: -3 | 3 | 0, seeds only\n"
    let files = crate::read_rust_files(&["plots/grown-halves-wrongly"]).unwrap()
    break run(Path::new("plots/grown-halves-wrongly"), Path::new("/tmp/sapling-grown/halves-told-wrongly"), &files, None).unwrap().unwrap().report when "seed    src/lib.b:1 half passed\n        broke: src/lib.b:3: got 4, wanted 3\nresult: ok. 1 passed; 0 failed; 0 rejected; 0 not run\nscore: -3 | 3 | 0, seeds only\n"
}
