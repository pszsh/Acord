seed grown {
    make map(grown(2).entries, |e| e.seed) when ["s0", "s1"]
    break map(grown(1).entries, |e| e.seed) when ["s0", "s1"]
}

seed shape {
    make shape(4).side when 4
    break shape(3).side when 4
}
