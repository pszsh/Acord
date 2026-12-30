seed drawn_row as row {
    make row(&[(0.0, 0.0), (18.2, 18.2), (36.4, 54.6), (54.6, 72.8)], 36.399994, 18.2).round() when 55.0
    break row(&[(0.0, 0.0), (18.2, 18.2), (36.4, 54.6), (54.6, 72.8)], 18.199997, 18.2).round() when 55.0
}

seed unfolded_place as place {
    make place(600, (300, 40), (268, 100)) when (Some(332.0f32), 60.0f32)
    break place(599, (300, 40), (268, 100)) when (Some(332.0f32), 60.0f32)

    make place(599, (300, 40), (268, 100)) when (None, 100.0f32)
    break place(600, (300, 40), (268, 100)) when (None, 100.0f32)
}

seed carried {
    make carried(300.0, 120.0, 4.0) when 176.0
    break carried(300.0, 296.0, 4.0) when 176.0

    make carried(300.0, 340.0, 0.0) when 0.0
    break carried(300.0, 260.0, 0.0) when 0.0
}
