let joined = "seed half as h {\n    make h(4) when 2\n}\n\nseed half as again {\n    make again(6) when 3\n}\n\nseed other {\n}\n\nbranch [half, twice] as [h, t] {\n}\n\nseed twice as t {\n}"
let on = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<String>>()

seed lineage {
    make lineage(joined).last().cloned() when Some(("t".to_string(), on(&[])))
    make lineage(joined)[3].clone() when ("half, twice".to_string(), on(&["h", "again", "t"]))
    break lineage(&joined.replace("seed twice as t", "seed other as t"))[3].clone() when ("half, twice".to_string(), on(&["h", "again", "t"]))

    seed lineage as nested {
        make nested("seed half {\n    make half(4) when 2\n\n    seed half as deeper {\n        make deeper(8) when 4\n    }\n}")[1].clone() when ("deeper".to_string(), on(&["half"]))
        break nested("seed half {\n    make half(4) when 2\n\n    as deeper\n    make deeper(8) when 4\n}")[1].clone() when ("deeper".to_string(), on(&["half"]))
    }
}

seed cases {
    make cases("seed half {\n    make half(n) <= 127 for n in 0..=255\n}") when [(1usize, Word::Make, "half(n) <= 127".to_string(), [None, Some("n in 0..=255".to_string()), None])]
    break cases("seed half {\n    break half(n) <= 127 for n in 0..=255\n}") when [(1usize, Word::Make, "half(n) <= 127".to_string(), [None, Some("n in 0..=255".to_string()), None])]

    make cases("seed half {\n    hole half(9) <= 4 by |n| n\n}") when [(1usize, Word::Hole, "half(9) <= 4".to_string(), [None, None, Some("|n| n".to_string())])]
    break cases("seed half {\n    break half(9) <= 4 by |n| n\n}") when [(1usize, Word::Hole, "half(9) <= 4".to_string(), [None, None, Some("|n| n".to_string())])]

    make cases("seed half {\n    make half(\"a for b\") when 3\n}") when [(1usize, Word::Make, "half(\"a for b\")".to_string(), [Some("3".to_string()), None, None])]
    break cases("seed half {\n    make half(b) when 3 for b in [6]\n}") when [(1usize, Word::Make, "half(\"a for b\")".to_string(), [Some("3".to_string()), None, None])]
}

seed called_with as called {
    make called("h(2.5, [1, 2], f(3, 4)).round()", "h") when Some((on(&["2.5", "[1, 2]", "f(3, 4)"]), ".round()".to_string()))
    break called("h(2.5, [1, 2], f(3, 4)).round() + 1", "h") when Some((on(&["2.5", "[1, 2]", "f(3, 4)"]), ".round()".to_string()))
}

seed tables {
    make tables("seed half as h {\n    make h(7).round() when 4\n    break h(8).round() when 5\n}") when [Some(".round()".to_string())]
    break tables("seed half as h {\n    make h(7).round() when 4\n    break h(8) when 5\n}") when [Some(".round()".to_string())]

    make tables("seed half {\n    make half(7) when 4\n    break half(n) when 5 for n in [8]\n}") when [None]
    break tables("seed half {\n    make half(7) when 4\n    break half(8) when 5\n}") when [None]
}
