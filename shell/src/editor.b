let loaded = "# Rent\n\n| month | paid |\n"

seed unchanged_since_load {
    make unchanged_since_load(loaded, loaded, false) when true
    break unchanged_since_load(loaded + "march", loaded, false) when true
}

seed unchanged_since_load {
    make unchanged_since_load(loaded, loaded, true) when false
    break unchanged_since_load(loaded, loaded, false) when false
}
