seed Tally::total as total {
    make total(&Tally::new().add(4).add(5)) when 8
    break total(&Tally::new().add(4)) when 8

    seed Tally::add as add {
        make total(&add(Tally::new(), 2)) when 2
        break total(&add(Tally::new(), 0)) when 2
    }
}
