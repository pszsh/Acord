seed drawn_row as row {
    make row(&[(0.0, 0.0), (18.2, 18.2), (36.4, 54.6), (54.6, 72.8)], 36.399994, 18.2).round() when 55.0
    break row(&[(0.0, 0.0), (18.2, 18.2), (36.4, 54.6), (54.6, 72.8)], 18.199997, 18.2).round() when 55.0
}

seed carried {
    make carried(300.0, 120.0, 4.0) when 176.0
    break carried(300.0, 296.0, 4.0) when 176.0

    make carried(300.0, 340.0, 0.0) when 0.0
    break carried(300.0, 260.0, 0.0) when 0.0
}
