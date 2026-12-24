seed ink as heavier {
    make heavier("Unsigned", 450, false, "n") > heavier("Unsigned", 400, false, "n")
    break heavier("Unsigned", 400, false, "n") > heavier("Unsigned", 450, false, "n")
}

seed ink as between_stops {
    make between_stops("Signed", 650, false, "n") < between_stops("Signed", 700, false, "n")
    break between_stops("Signed", 750, false, "n") < between_stops("Signed", 700, false, "n")
}

seed line_reach as reach {
    make reach("Unsigned", 700, "bdfghijklpqyHQ") < 1000.0
    break reach("Unsigned", 700, "bdfghijklpqyHQÅ") < 1000.0
}

seed crate::kern as kern {
    make kern("Unsigned", 700, 'W', 'a') < kern("Unsigned", 700, 'H', 'n')
    break kern("Unsigned", 700, 'H', 'l') < kern("Unsigned", 700, 'H', 'n')

    make kern("Unsigned", 400, 'f', 'f') < kern("Unsigned", 400, 'f', 't')
    break kern("Unsigned", 400, 'f', 't') < kern("Unsigned", 400, 'f', 't')
}

seed instance {
    make instance("Unsigned", 800, true, "") when None
    break instance("Unsigned", 700, true, "") when None
}
