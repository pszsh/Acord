pub fn reach_of(turn: &shapes::turn::Turn) -> f64 {
    turn.reach
}

pub fn span(v: shapes::V3) -> f32 {
    v.x + v.y + v.z
}
