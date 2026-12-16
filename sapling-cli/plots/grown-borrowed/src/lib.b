seed Weights::scaled {
    make Weights::scaled(weights(), [[2, 2, 2]]) when 12
    break Weights::scaled(weights(), []) when 12
}

seed Weights::new {
    make Weights::new([1, 2]) when "Weights { values: [1.0, 2.0] }"
    break Weights::new([1]) when "Weights { values: [1.0, 2.0] }"
}
