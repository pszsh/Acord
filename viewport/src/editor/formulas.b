seed cells_shown {
    make cells_shown("| a | b |\n| --- | --- |\n| 4 | /= A2 * 3 |\n| 1.5 | /= sum(A2:A3) |\n").unwrap() when ["B2 12", "B3 5.5"]
    break cells_shown("| a | b |\n| --- | --- |\n| 4 | /= A2 * 3 |\n| 2.5 | /= sum(A2:A3) |\n").unwrap() when ["B2 12", "B3 5.5"]

    seed cells_shown {
        make cells_shown("| a | b |\n| --- | --- |\n| 4 | /= A2 * 3 |\n| 1.5 | /= nothing(A2) |\n").unwrap() when ["B2 12", "B3 ⚠ cannot find function `nothing` in this scope"]
        break cells_shown("fn nothing(x) {\n    x - x\n}\n\n| a | b |\n| --- | --- |\n| 4 | /= A2 * 3 |\n| 1.5 | /= nothing(A2) |\n").unwrap() when ["B2 12", "B3 ⚠ cannot find function `nothing` in this scope"]
    }
}

seed cells_shown {
    make cells_shown("# one\n\n### Rent\n\n| a |\n| --- |\n| 700 |\n\n# two\n\n| b |\n| --- |\n| /= @rent:A2 * 2 |\n").unwrap() when ["A2 1400"]
    break cells_shown("# one\n\n#### Rent\n\n| a |\n| --- |\n| 700 |\n\n# two\n\n| b |\n| --- |\n| /= @rent:A2 * 2 |\n").unwrap() when ["A2 1400"]
}
