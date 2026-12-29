let source = "use a\n\nfn one(x) {\n    x\n}\n\n/// two\nfn two(x) {\n    x\n}\n\nfn both(x) {\n    one(two(x))\n}"
let tests = "seed one {\n    make one(1) when 1\n    break one(2) when 1\n\n    make one(3) when 3\n    break one(4) when 3\n}\n\nseed two {\n    make two(1) when 1\n    break two(2) when 1\n}\n\nbranch [one, two] as [o, t] {\n    make both(1) when 1\n    break both(o(2)) when 1\n}"

seed set_level as level {
    make level(source, tests, 1, 0) when [(5.0f32, 5.0f32), (17.0, 17.0), (25.0, 25.0)]
    break level(source, "seed two {\n}\n\nseed one {\n}", 1, 0) when [(5.0f32, 5.0f32), (17.0, 17.0), (25.0, 25.0)]

    make level(source, tests, 1, 1) when [(5.0f32, 5.0f32), (17.0, 17.0), (25.0, 25.0)]
    break level(source, tests, 1, 6) when [(5.0f32, 5.0f32), (17.0, 17.0), (25.0, 25.0)]

    seed set_level as titled {
        make titled(source, tests, 2.5, 2) when [(6.5f32, 6.5f32), (18.5, 18.5), (26.5, 26.5)]
        break titled(source, tests, 3, 2) when [(6.5f32, 6.5f32), (18.5, 18.5), (26.5, 26.5)]
    }

    seed set_level as absent {
        make absent("fn one(x) { x }", "seed other {\n}", 1, 0) when []
        break absent("fn one(x) { x }", "seed one {\n}", 1, 0) when []
    }
}

seed gap_heights as under {
    make under("fn one(x) {\n    x\n}\n\nfn two(x) { x }", "seed one {\n}\n\nseed two {\n}") when [(3usize, 2.0f32), (5, 2.0)]
    break under("fn one(x) {\n    x\n}\n\nfn two(x) { x }", "seed one {\n}") when [(3usize, 2.0f32), (5, 2.0)]
}

seed tests_lead as lead {
    make lead(Some((134.2, 134.2003)), (134.2, 170.6))
    break lead(Some((134.2, 134.2003)), (170.6, 134.2003))

    make lead(None, (0.0, 90.0)) when false
    break lead(Some((0.0, 0.0)), (0.0, 90.0)) when false
}
