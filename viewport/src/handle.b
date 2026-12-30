seed room {
    make room(Held::Tool, Held::Nothing) when Some(Place::Bottom)
    break room(Held::Tool, Held::Tool) when Some(Place::Bottom)
}

seed room {
    make room(Held::Nothing, Held::Document) when Some(Place::Bottom)
    break room(Held::Nothing, Held::Nothing) when Some(Place::Bottom)
}

seed room as beside_files {
    make beside_files(Held::Files, Held::Nothing) when Some(Place::Side)
    break beside_files(Held::Tool, Held::Nothing) when Some(Place::Side)

    make beside_files(Held::Files, Held::Tool) when Some(Place::Side)
    break beside_files(Held::Tool, Held::Tool) when Some(Place::Side)
}

seed side_after as side {
    make side(&["files", "tests", "files", "tests"]) when [Held::Files, Held::Document, Held::Files, Held::Document]
    break side(&["files", "files", "files", "tests"]) when [Held::Files, Held::Document, Held::Files, Held::Document]

    make side(&["tests", "files", "files", "tests"]) when [Held::Document, Held::Files, Held::Document, Held::Nothing]
    break side(&["tests", "files", "tests", "tests"]) when [Held::Document, Held::Files, Held::Document, Held::Nothing]
}
