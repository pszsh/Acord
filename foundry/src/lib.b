seed ink as heavier {
    make heavier("Unsigned", 450, false, "n") > heavier("Unsigned", 400, false, "n")
    break heavier("Unsigned", 400, false, "n") > heavier("Unsigned", 450, false, "n")
}

seed ink as between_stops {
    make between_stops("Signed", 650, false, "n") < between_stops("Signed", 700, false, "n")
    break between_stops("Signed", 750, false, "n") < between_stops("Signed", 700, false, "n")
}

seed instance {
    make instance("Unsigned", 800, true, "") when []
    break instance("Unsigned", 700, true, "") when []
}
