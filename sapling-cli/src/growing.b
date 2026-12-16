seed run {
    let root = "sapling-cli/plots/grown-halves"
    make map(run(root, "/tmp/sapling-grown/halves", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["half passed"]
    let root = "sapling-cli/plots/grown-halves-wrongly"
    break map(run(root, "/tmp/sapling-grown/halves-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["half passed"]

    seed run {
        let root = "sapling-cli/plots/grown-wide-past"
        make map(run(root, "/tmp/sapling-grown/wide-past", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["wide passed"]
        let root = "sapling-cli/plots/grown-wide-within"
        break map(run(root, "/tmp/sapling-grown/wide-within", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["wide passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-tallies"
        make map(run(root, "/tmp/sapling-grown/tallies", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["Tally::total passed", "Tally::add passed"]
        let root = "sapling-cli/plots/grown-tallies-wrongly"
        break map(run(root, "/tmp/sapling-grown/tallies-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["Tally::total passed", "Tally::add passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-totals"
        make map(run(root, "/tmp/sapling-grown/totals", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["total passed"]
        let root = "sapling-cli/plots/grown-totals-wrongly"
        break map(run(root, "/tmp/sapling-grown/totals-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["total passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-lent"
        make map(run(root, "/tmp/sapling-grown/lent", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["bump passed"]
        let root = "sapling-cli/plots/grown-lent-wrongly"
        break map(run(root, "/tmp/sapling-grown/lent-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["bump passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-borrowed"
        make map(run(root, "/tmp/sapling-grown/borrowed", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["Weights::scaled passed", "Weights::new passed"]
        let root = "sapling-cli/plots/grown-borrowed-wrongly"
        break map(run(root, "/tmp/sapling-grown/borrowed-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["Weights::scaled passed", "Weights::new passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-fields"
        make map(run(root, "/tmp/sapling-grown/fields", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["grown passed", "shape passed"]
        let root = "sapling-cli/plots/grown-fields-wrongly"
        break map(run(root, "/tmp/sapling-grown/fields-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["grown passed", "shape passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-moved"
        make map(run(root, "/tmp/sapling-grown/moved", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["spend passed"]
        let root = "sapling-cli/plots/grown-moved-once"
        break map(run(root, "/tmp/sapling-grown/moved-once", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["spend passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-pairs"
        make map(run(root, "/tmp/sapling-grown/pairs", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["swapped passed"]
        let root = "sapling-cli/plots/grown-pairs-wrongly"
        break map(run(root, "/tmp/sapling-grown/pairs-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["swapped passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-lanes"
        make map(run(root, "/tmp/sapling-grown/lanes", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["largest passed"]
        let root = "sapling-cli/plots/grown-lanes-wrongly"
        break map(run(root, "/tmp/sapling-grown/lanes-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["largest passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-read"
        make map(run(root, "/tmp/sapling-grown/read", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["make passed", "read passed"]
        let root = "sapling-cli/plots/grown-read-wrongly"
        break map(run(root, "/tmp/sapling-grown/read-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["make passed", "read passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-tuples"
        make map(run(root, "/tmp/sapling-grown/tuples", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["split passed", "tagged passed"]
        let root = "sapling-cli/plots/grown-tuples-wrongly"
        break map(run(root, "/tmp/sapling-grown/tuples-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["split passed", "tagged passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-values"
        make map(run(root, "/tmp/sapling-grown/values", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["reach passed", "length passed"]
        let root = "sapling-cli/plots/grown-values-wrongly"
        break map(run(root, "/tmp/sapling-grown/values-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["reach passed", "length passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-nested"
        make map(run(root, "/tmp/sapling-grown/nested", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["group passed"]
        let root = "sapling-cli/plots/grown-nested-wrongly"
        break map(run(root, "/tmp/sapling-grown/nested-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["group passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-binary"
        make map(run(root, "/tmp/sapling-grown/binary", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["twice passed"]
        let root = "sapling-cli/plots/grown-binary-wrongly"
        break map(run(root, "/tmp/sapling-grown/binary-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["twice passed"]
    }

    seed run {
        let root = "sapling-cli/plots/grown-crates"
        make map(run(root, "/tmp/sapling-grown/crates", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["reach_of passed", "span passed", "level passed"]
        let root = "sapling-cli/plots/grown-crates-wrongly"
        break map(run(root, "/tmp/sapling-grown/crates-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["reach_of passed", "span passed", "level passed"]

        seed run {
            let good = "sapling-cli/plots/grown-crates"
            let wrong = "sapling-cli/plots/grown-crates-wrongly"
            let built_first = run(good, "/tmp/sapling-grown/crates", crate::read_rust_files([good]), [])
            make map(run(wrong, "/tmp/sapling-grown/crates-wrongly", crate::read_rust_files([wrong]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["reach_of failed", "span failed", "level failed"]
            let built_first = run(wrong, "/tmp/sapling-grown/crates-wrongly", crate::read_rust_files([wrong]), [])
            break map(run(good, "/tmp/sapling-grown/crates", crate::read_rust_files([good]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["reach_of failed", "span failed", "level failed"]
        }
    }
}

seed run {
    let root = "sapling-cli/plots/grown-halves"
    make run(root, "/tmp/sapling-grown/halves-told", crate::read_rust_files([root]), [])[0].report when "seed    src/lib.b:1 half                                     passed\n        broke: src/lib.b:3: got 4, wanted 3\n\nresult: ok. 1 passed; 0 failed; 0 rejected; 0 not run\nscore: -3 | 3 | 0, seeds only\n"
    let root = "sapling-cli/plots/grown-halves-wrongly"
    break run(root, "/tmp/sapling-grown/halves-told-wrongly", crate::read_rust_files([root]), [])[0].report when "seed    src/lib.b:1 half                                     passed\n        broke: src/lib.b:3: got 4, wanted 3\n\nresult: ok. 1 passed; 0 failed; 0 rejected; 0 not run\nscore: -3 | 3 | 0, seeds only\n"
}

seed run {
    let root = "sapling-cli/plots/grown-asserted"
    make map(run(root, "/tmp/sapling-grown/asserted", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["guarded passed", "summed passed"]
    let root = "sapling-cli/plots/grown-asserted-wrongly"
    break map(run(root, "/tmp/sapling-grown/asserted-wrongly", crate::read_rust_files([root]), [])[0].entries, |e| e.seed + " " + e.verdict) when ["guarded passed", "summed passed"]
}
