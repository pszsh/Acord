seed Tally::total as total {
    make total(add(add(Tally::new(), 4), 5)) when 9
    break total(add(Tally::new(), 4)) when 9

    seed Tally::add as add {
        make total(add(Tally::new(), 2)) when 2
        break total(add(Tally::new(), 0)) when 2
    }
}
