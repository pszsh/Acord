let tests = "seed half as h {\n    make h(4) when 2\n    break h(5) when 2\n\n    seed half {\n    }\n}\n\nbranch [half, twice] as [h, t] {\n}"
let passed = (Half::Passed, Half::Passed)
let unknown = (Half::Unknown, Half::Unknown)

let ran = "seed    src/a.b:1 half passed\n        broke: src/a.b:3: got 4, wanted 3\nseed    src/a.b:6 half                 failed  src/a.b:7: got 3, wanted 4\nresult: failed. 1 passed; 1 failed; 0 rejected; 0 not run\nerror: test failed, to rerun pass `--lib`"
let unbuilt = "error: `;;` needs `enable complex`\n  --> src/a.a:11:17\n   |\nerror[E0425]: cannot find value `x`\n --> src/a.b:2:10\n\nerror: could not compile `a` (lib test) due to 2 previous errors"

let cases = "seed half as h {\n    make h(7) when 3\n    break h(8) when 3\n}\n\nseed half {\n    make half(7) when 4\n    break half(8) when 3\n}"

seed cases_shown as cases_of {
    make cases_of("src/a.b:1 half\tpassed\nsrc/a.b:6 half\tfailed", ran, "src/a.b", cases) when [(1usize, "= 3".to_string()), (2, "= 4  ≠ 3".to_string()), (6, "= 3  expected 4".to_string())]
    break cases_of("src/a.b:1 half\tfailed\nsrc/a.b:6 half\tfailed", ran, "src/a.b", cases) when [(1usize, "= 3".to_string()), (2, "= 4  ≠ 3".to_string()), (6, "= 3  expected 4".to_string())]

    let holed = "seed along {\n    make along(5) when 0.5\n    hole along(13) <= 1 by |value| value / 10\n}"
    make cases_of("src/a.b:1 along\tpassed", "        hole: src/a.b:3: got 1.3\nresult: ok", "src/a.b", holed) when [(1usize, "= 0.5".to_string()), (2, "= 1.3".to_string())]
    break cases_of("src/a.b:1 along\tpassed", "        hole: src/b.b:3: got 1.3\nresult: ok", "src/a.b", holed) when [(1usize, "= 0.5".to_string()), (2, "= 1.3".to_string())]

    let same = "seed half {\n    make half(7) when 4\n    break half(8) when 4\n}"
    make cases_of("src/a.b:1 half\trejected", "seed    src/a.b:1 half                 rejected  src/a.b:3: the breaking case passed\nresult: failed", "src/a.b", same) when [(1usize, "= 4".to_string()), (2, "= 4  expected ≠ 4".to_string())]
    break cases_of("src/a.b:1 half\tfailed", "seed    src/a.b:1 half                 failed  src/a.b:2: got 3, wanted 4\nresult: failed", "src/a.b", same) when [(1usize, "= 4".to_string()), (2, "= 4  expected ≠ 4".to_string())]

    let over = "seed half {\n    make half(n) <= 127 for n in 0..=255\n    break half(n) when 3 for n in 6..=9\n}"
    let swept = "        held: src/a.b:2: true for all 256 values of u8\n        broke: src/a.b:3: got 4, wanted 3 for n = 8\nresult: ok"
    make cases_of("src/a.b:1 half\tpassed", swept, "src/a.b", over) when [(1usize, "= true  all 256 values of u8".to_string()), (2, "= 4  ≠ 3  n = 8".to_string())]
    break cases_of("src/a.b:1 half\tpassed", ran, "src/a.b", over) when [(1usize, "= true  all 256 values of u8".to_string()), (2, "= 4  ≠ 3  n = 8".to_string())]
}

seed said_shown as said {
    make said(ran, "src/a.b") when [(2usize, "= 4  ≠ 3".to_string(), false), (6, "= 3  expected 4".to_string(), true)]
    break said(ran, "src/b.b") when [(2usize, "= 4  ≠ 3".to_string(), false), (6, "= 3  expected 4".to_string(), true)]

    make said("broke: a.b:3: got [12020.0, 7.5], wanted [8792, 16254]", "a.b") when [(2usize, "= [12020, 7.5]  ≠ [8792, 16254]".to_string(), false)]
    break said("broke: a.b:3: got [12020.0, 7.5], wanted [8792.0, 16254.0]", "a.b") when [(2usize, "= [12020, 7.5]  ≠ [8792, 16254]".to_string(), false)]

    make said(unbuilt, "src/a.b") when [(0usize, "a.a:11: `;;` needs `enable complex`".to_string(), true), (1, "cannot find value `x`".to_string(), true)]
    break said(ran, "src/a.b") when [(0usize, "a.a:11: `;;` needs `enable complex`".to_string(), true), (1, "cannot find value `x`".to_string(), true)]
}

seed in_the_note as noted {
    make noted("/t/src/a.b:21: branch [half, twice]", Path::new("/t/src/a.b")) when "a.b:21: branch [half, twice]"
    break noted("/t/src/a.b:21: branch [half, twice]", Path::new("/u/src/a.b")) when "a.b:21: branch [half, twice]"
}

seed tests_shown as shown {
    make shown("src/a.b:1 half\tpassed\nsrc/a.b:5 half\trejected\nsrc/a.b:9 half, twice\tfailed", "src/a.b", tests) when [(0usize, passed), (4, (Half::Passed, Half::Failed)), (8, (Half::Failed, Half::Unknown))]
    break shown("src/a.b:1 half\tpassed\nsrc/a.b:5 half\tpassed\nsrc/a.b:9 half, twice\tpassed", "src/a.b", tests) when [(0usize, passed), (4, (Half::Passed, Half::Failed)), (8, (Half::Failed, Half::Unknown))]

    make shown("a.b:1 half\tpassed\na.b:4 half\tfailed\na.b:8 half\tpassed", "a.b", "seed half as h {\n    make h(4) when 2 as u8\n\n    as below\n    make below(2) when 1\n}\n\nbelow as last {\n}") when [(0usize, passed), (3, (Half::Failed, Half::Unknown)), (7, passed)]
    break shown("a.b:1 half\tpassed\na.b:4 half\tfailed\na.b:8 half\tpassed", "a.b", "seed half as h {\n    make h(4) when 2 as u8\n\n    let below = 1\n    make h(2) when 1\n}\n\nthird as last {\n}") when [(0usize, passed), (3, (Half::Failed, Half::Unknown)), (7, passed)]

    make shown("src/a.b:2 half\tpassed", "src/a.b", "seed half {\n}") when [(0usize, unknown)]
    break shown("src/a.b:1 half\tpassed", "src/a.b", "seed half {\n}") when [(0usize, unknown)]

    make shown("src/aa.b:1 half\tpassed", "src/a.b", "seed half {\n}") when [(0usize, unknown)]
    break shown("src/a.b:1 half\tpassed", "src/a.b", "seed half {\n}") when [(0usize, unknown)]
}
