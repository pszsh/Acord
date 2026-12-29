let tests = "seed half as h {\n    make h(4) when 2\n    break h(5) when 2\n\n    seed half {\n    }\n}\n\nbranch [half, twice] as [h, t] {\n}"
let passed = (Half::Passed, Half::Passed)
let unknown = (Half::Unknown, Half::Unknown)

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
