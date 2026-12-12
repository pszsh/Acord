seed split {
    make split(7.25)[1] when 0.25
    break split(7.25)[0] when 0.25
}

seed tagged {
    make tagged("ab")[0].name when "ab"
    break tagged("abc")[0].name when "ab"
}
