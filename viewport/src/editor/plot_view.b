let text = "use a\n\n/// half\nfn half(n) {\n    n / 2\n}\n\nfn twice(n) { 2 * n }\n"

seed functions_of {
    make functions_of(text, &[3, 7]) when [None, None, Some(0usize), Some(0), Some(0), Some(0), None, Some(1), None]
    break functions_of(&text.replace("/// half", ""), &[3, 7]) when [None, None, Some(0usize), Some(0), Some(0), Some(0), None, Some(1), None]
}

seed outcome {
    make outcome([5usize, 0, 0, 0]) when "ok"
    break outcome([4usize, 0, 0, 1]) when "ok"

    make outcome([0usize, 0, 0, 5]) when "not run"
    break outcome([0usize, 1, 0, 4]) when "not run"

    make outcome([4usize, 0, 1, 0]) when "failed"
    break outcome([5usize, 0, 0, 0]) when "failed"
}

let one = crate::grown::tests("seed half {\n    make half(4) when 2\n    break half(5) when 2\n}")
let told = |line: usize| Said { line, text: "said".to_string(), tone: Tone::Wrong }

seed said_of_the_file as of_file {
    make of_file(&[told(0), told(1), told(2)], &one) when [told(0)]
    break of_file(&[told(1), told(2)], &one) when [told(0)]
}

seed tallied {
    make tallied(&[(Half::Passed, Half::Passed), (Half::Failed, Half::Unknown), (Half::Passed, Half::Failed), (Half::Unknown, Half::Unknown), (Half::Passed, Half::Passed)]) when [2usize, 1, 1, 1]
    break tallied(&[(Half::Passed, Half::Passed), (Half::Failed, Half::Unknown), (Half::Failed, Half::Unknown), (Half::Unknown, Half::Unknown), (Half::Passed, Half::Passed)]) when [2usize, 1, 1, 1]
}
