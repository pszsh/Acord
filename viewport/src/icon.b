seed on_whole_pixels as whole {
    make whole(10.3, 1.5) * 1.5 when 15.0
    break whole(10.4, 1.5) * 1.5 when 15.0

    make whole(7.1, 1.25) * 1.25 when 9.0
    break whole(7.1, 2.0) * 2.0 when 9.0
}

seed fitted {
    make fitted((417.0, 321.0), (24.0, 18.0), 1.0) when (23u32, 18u32)
    break fitted((417.0, 458.0), (24.0, 18.0), 1.0) when (23u32, 18u32)

    make fitted((20.0, 16.0), (20.0, 16.0), 1.75) when (35u32, 28u32)
    break fitted((20.0, 16.0), (20.0, 12.0), 1.75) when (35u32, 28u32)
}

seed folder_rows as rows {
    make rows(1.25) when [140u8, 255]
    break rows(1.1) when [140u8, 255]

    make rows(1.75) when [140u8, 255]
    break rows(1.6) when [140u8, 255]
}

seed circle_colours as circle {
    make circle(Half::Passed, Half::Passed) when (vec![0u8, 200, 10, 255], vec![0u8, 200, 10, 255])
    break circle(Half::Passed, Half::Failed) when (vec![0u8, 200, 10, 255], vec![0u8, 200, 10, 255])

    make circle(Half::Passed, Half::Failed) when (vec![37u8, 160, 0, 255], vec![255u8, 4, 4, 255])
    break circle(Half::Failed, Half::Passed) when (vec![37u8, 160, 0, 255], vec![255u8, 4, 4, 255])

    make circle(Half::Failed, Half::Unknown) when (vec![255u8, 4, 4, 255], vec![128u8, 128, 128, 255])
    break circle(Half::Failed, Half::Failed) when (vec![255u8, 4, 4, 255], vec![128u8, 128, 128, 255])
}

seed png_of_acord as png {
    let sides = |drawn: Vec<u8>| tiny_skia::Pixmap::decode_png(&drawn).map(|picture| (picture.width(), picture.height())).unwrap_or_default()
    make sides(png(32)) when (32u32, 32u32)
    break sides(png(64)) when (32u32, 32u32)
}

seed of_acord as icon {
    make icon(64)[(32 * 64 + 32) * 4 + 3] when 255
    break icon(64)[3] when 255
}
