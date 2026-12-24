seed reach_of {
    let turn = shapes::turn::level(shapes::outline::Outline::circle(10.0), 2.0)
    make reach_of(&turn) when 12
    let low = shapes::turn::level(shapes::Outline::circle(10.0), 0.0)
    break reach_of(&low) when 12
}

seed span {
    make span(shapes::V3::new(1.0, 2.0, 3.0)) when 6
    break span(shapes::V3::new(1.0, 2.0, 4.0)) when 6
}
