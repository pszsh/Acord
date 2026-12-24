seed room {
    make room(Held::Tool, Held::Nothing) when Some(Place::Bottom)
    break room(Held::Tool, Held::Tool) when Some(Place::Bottom)
}

seed room {
    make room(Held::Nothing, Held::Document) when Some(Place::Bottom)
    break room(Held::Nothing, Held::Nothing) when Some(Place::Bottom)
}
